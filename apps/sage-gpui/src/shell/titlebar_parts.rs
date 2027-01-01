//! TitleBar helpers: theme toggle, active titles,
//! and `[ Surface | Agent | Editor ]` level switch.

use gpui::{
    Action, App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Toggled, Window, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use sage_domain::chat::{WorkbenchWindowMode, display_chat_title};

use super::chat_search_text::first_line;
use super::close_guard;
use crate::shell::{
    NavigateBack, NavigateForward, OpenSettings, SwitchToAgentMode, SwitchToEditorMode,
    SwitchToSurface, ToggleSidebar, with_keys,
};
use crate::state::{SurfacePage, WorkbenchState};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{Labeled as _, picks};

/// A chat that has no name yet goes by the first line of its unsent text.
pub(crate) fn named_by_text(title: &str, unsent: &str) -> String {
    let title = display_chat_title(title);
    match first_line(unsent) {
        line if title == "New chat" && !line.is_empty() => line,
        _ => title,
    }
}

pub(super) fn editor_command_center_label(snap: &WorkbenchState) -> String {
    match &snap.active_project {
        None => "Search files".to_owned(),
        Some(_) if snap.is_active_project_private() => "Local Scratch".to_owned(),
        Some(project) if project.name.trim().is_empty() => "Search files".to_owned(),
        Some(project) => project.name.clone(),
    }
}

pub(super) fn bar_button(
    id: &'static str,
    icon: Icon,
    label: impl Into<SharedString>,
    color: Hsla,
) -> Button {
    Button::new(id)
        .debug_selector(move || id.to_owned())
        .ghost()
        .compact()
        .p_0()
        .size(px(28.0))
        .rounded(px(7.0))
        .labeled(label)
        .child(icon.text_color(color))
}

pub(super) fn settings_button(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    cx: &App,
) -> impl IntoElement {
    let in_settings = snap.window_mode == WorkbenchWindowMode::Surface
        && snap.surface_page == SurfacePage::Settings;
    let label = if snap.window_mode == WorkbenchWindowMode::Editor {
        SharedString::from("Sage Settings")
    } else {
        with_keys("Settings", &OpenSettings, cx)
    };
    let color = if in_settings {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    bar_button(
        "titlebar-settings",
        Icon::new(IconName::Settings).size(px(15.0)),
        label,
        color,
    )
    .when(in_settings, |btn| btn.bg(palette.row_hover))
    .on_click(picks(state, |s, _, cx| s.open_settings_page(cx)))
}

pub(super) fn panel_button(
    id: &'static str,
    icon: &'static str,
    label: impl Into<SharedString>,
    is_open: bool,
    palette: SagePalette,
) -> Button {
    let icon = Icon::empty().path(icon).size(px(16.0));
    if is_open {
        bar_button(id, icon, label, palette.text_primary).bg(palette.row_hover)
    } else {
        bar_button(id, icon, label, palette.text_secondary)
    }
}

pub(super) fn sidebar_button(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    cx: &App,
) -> Button {
    let open = snap.sidebar_open();
    let icon = if open {
        "chrome/panel-left-open-filled.svg"
    } else {
        "chrome/panel-left.svg"
    };
    let label = with_keys("Toggle sidebar", &ToggleSidebar, cx);
    panel_button("titlebar-toggle-sidebar", icon, label, open, palette)
        .on_click(picks(state, |s, _, cx| s.toggle_sidebar(cx)))
}

pub(super) fn right_side_button(
    id: &'static str,
    label: impl Into<SharedString>,
    open: bool,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> Button {
    let icon = if open {
        "chrome/panel-right-open-filled.svg"
    } else {
        "chrome/panel-right-close.svg"
    };
    panel_button(id, icon, label, open, palette)
        .on_click(picks(state, |s, _, cx| s.toggle_right_side(cx)))
}

pub(super) fn history_buttons(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    shows_forward: bool,
    palette: SagePalette,
    cx: &App,
) -> impl Iterator<Item = Button> + use<> {
    let button = |id, icon, label, possible, go: fn(&mut WorkbenchState, &mut Context<_>)| {
        let color = if possible {
            palette.text_secondary
        } else {
            palette.text_muted
        };
        bar_button(id, Icon::new(icon).size(px(15.0)), label, color)
            .disabled(!possible)
            .on_click(picks(state, move |s, _, cx| go(s, cx)))
    };
    let back = button(
        "titlebar-nav-back",
        IconName::ArrowLeft,
        with_keys("Back", &NavigateBack, cx),
        snap.can_navigate_back(),
        WorkbenchState::navigate_back,
    );
    let forward = shows_forward.then(|| {
        button(
            "titlebar-nav-forward",
            IconName::ArrowRight,
            with_keys("Forward", &NavigateForward, cx),
            snap.can_navigate_forward(),
            WorkbenchState::navigate_forward,
        )
    });
    std::iter::once(back).chain(forward)
}

pub(super) fn render_recording_sign(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> impl IntoElement {
    h_flex()
        .debug_selector(|| "titlebar-recording".into())
        .flex_shrink_0()
        .h(px(28.0))
        .pl(px(10.0))
        .pr(px(3.0))
        .gap(px(6.0))
        .rounded(px(8.0))
        .bg(palette.danger_surface)
        .text_size(ui_px(12.0))
        .text_color(palette.text_primary)
        .child(div().size(px(7.0)).rounded_full().bg(palette.danger))
        .child("Recording")
        .child(
            div()
                .debug_selector(|| "titlebar-recording-stop".into())
                .child(
                    Button::new("titlebar-recording-stop")
                        .ghost()
                        .xsmall()
                        .label("Stop")
                        .labeled("Stop dictation and keep the text")
                        .on_click(picks(state, |s, _, cx| s.stop_dictation_keeping_words(cx))),
                ),
        )
}

pub(super) fn render_mode_toggle(
    state: &Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    has_threads: bool,
    palette: SagePalette,
    cx: &App,
) -> impl IntoElement {
    let modes = [
        (
            WorkbenchWindowMode::Surface,
            "Surface",
            &SwitchToSurface as &dyn Action,
        ),
        (WorkbenchWindowMode::Agent, "Agent", &SwitchToAgentMode),
        (WorkbenchWindowMode::Editor, "Editor", &SwitchToEditorMode),
    ];
    let segments = modes.map(|(mode, name, keys)| {
        let active = active_mode == mode;
        let dimmed = !active && mode != WorkbenchWindowMode::Surface && !has_threads;
        let id = format!("mode-toggle-{}", name.to_lowercase());
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id)
            .labeled(with_keys(name, keys, cx))
            .aria_toggled(Toggled::from(active))
            .h(px(24.0))
            .px(px(10.0))
            .rounded_full()
            .text_size(ui_px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .text_color(palette.text_muted)
            .hover(|s| s.text_color(palette.text_primary))
            .when(active, |this| {
                this.bg(palette.seg_active).text_color(palette.text_primary)
            })
            .when(dimmed, |this| this.opacity(0.45))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(picks(state, move |s, _, cx| s.set_window_mode(mode, cx)))
            .child(name)
    });
    h_flex()
        .flex_shrink_0()
        .h(px(28.0))
        .p(px(2.0))
        .mx(px(4.0))
        .rounded_full()
        .bg(palette.hairline)
        .border_1()
        .border_color(palette.hairline)
        .children(segments)
}

const WINDOW_CONTROL_PX: f32 = 36.0;

pub(super) fn render_window_controls(
    state: &Entity<WorkbenchState>,
    window: &Window,
    palette: SagePalette,
) -> impl IntoElement {
    let supported = window.window_controls();
    let (toggle_label, toggle_icon) = if window.is_maximized() {
        ("Restore", IconName::WindowRestore)
    } else {
        ("Maximize", IconName::WindowMaximize)
    };
    let control = |id, label, icon: IconName, area: WindowControlArea| {
        let (hover_bg, hover_fg) = match area {
            WindowControlArea::Close => (palette.danger, gpui::white()),
            _ => (palette.row_hover, palette.text_primary),
        };
        let is_windows = cfg!(target_os = "windows");
        h_flex()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label)
            .w(px(WINDOW_CONTROL_PX))
            .h_full()
            .flex_shrink_0()
            .justify_center()
            .cursor_pointer()
            .text_color(palette.text_secondary)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .when(is_windows, |d| d.window_control_area(area))
            .when(!is_windows || area != WindowControlArea::Max, |d| {
                d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            })
            .child(Icon::new(icon).small())
    };
    let close_state = state.clone();

    h_flex()
        .id("window-controls")
        .flex_shrink_0()
        .h_full()
        .occlude()
        .when(supported.minimize, |row| {
            row.child(
                control(
                    "win-ctrl-minimize",
                    "Minimize",
                    IconName::WindowMinimize,
                    WindowControlArea::Min,
                )
                .on_click(|_, window, cx| {
                    cx.stop_propagation();
                    window.minimize_window();
                }),
            )
        })
        .when(supported.maximize, |row| {
            row.child(
                control(
                    "win-ctrl-maximize",
                    toggle_label,
                    toggle_icon,
                    WindowControlArea::Max,
                )
                .when(!cfg!(target_os = "windows"), |d| {
                    d.on_click(|_, window, cx| {
                        cx.stop_propagation();
                        window.zoom_window();
                    })
                }),
            )
        })
        .child(
            control(
                "win-ctrl-close",
                "Close",
                IconName::WindowClose,
                WindowControlArea::Close,
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                close_guard::handle_window_should_close(&close_state, window, cx);
            }),
        )
}
