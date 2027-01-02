//! TitleBar helpers: theme toggle, active titles,
//! and `[ Surface | Agent | Editor ]` level switch.

use gpui::{
    Action, App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, Orientation, ParentElement as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, WindowControlArea, div,
    prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_gpui_core::shell_shared::close_guard;
use sage_gpui_core::shell_shared::keybindings::{
    NavigateBack, NavigateForward, OpenSettings, SwitchToAgentMode, SwitchToEditorMode,
    SwitchToSurface, ToggleSidebar, with_keys,
};
use sage_gpui_core::state::{SurfacePage, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Labeled as _, picks};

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
    let label = with_keys("Settings", &OpenSettings, cx);
    let color = if in_settings {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    let button = bar_button(
        "titlebar-settings",
        Icon::new(IconName::Settings).size(px(15.0)),
        label,
        color,
    )
    .when(in_settings, |btn| btn.bg(palette.row_hover))
    .on_click(picks(state, |s, _, cx| s.open_unified_settings(cx)));
    div().relative().flex_shrink_0().child(button).children(
        sage_gpui_core::walkthrough::track_walkthrough_anchor(
            sage_gpui_core::walkthrough::WalkthroughAnchor::Settings,
            cx,
        ),
    )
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
    palette: SagePalette,
    cx: &App,
) -> [Button; 2] {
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
    [
        button(
            "titlebar-nav-back",
            IconName::ArrowLeft,
            with_keys("Back", &NavigateBack, cx),
            snap.can_navigate_back(),
            WorkbenchState::navigate_back,
        ),
        button(
            "titlebar-nav-forward",
            IconName::ArrowRight,
            with_keys("Forward", &NavigateForward, cx),
            snap.can_navigate_forward(),
            WorkbenchState::navigate_forward,
        ),
    ]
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

const MODE_ORDER: [WorkbenchWindowMode; 3] = [
    WorkbenchWindowMode::Surface,
    WorkbenchWindowMode::Agent,
    WorkbenchWindowMode::Editor,
];

#[derive(gpui::IntoElement)]
struct ModeToggle {
    state: Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    has_threads: bool,
    palette: SagePalette,
}

impl RenderOnce for ModeToggle {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handles_entity = window.use_keyed_state("titlebar-mode-toggle-focus", cx, |_, cx| {
            [cx.focus_handle(), cx.focus_handle(), cx.focus_handle()]
        });
        let handles = handles_entity.read(cx).clone();
        let palette = self.palette;
        let active_mode = self.active_mode;
        let modes = [
            (
                WorkbenchWindowMode::Surface,
                "Surface",
                &SwitchToSurface as &dyn Action,
            ),
            (WorkbenchWindowMode::Agent, "Agent", &SwitchToAgentMode),
            (WorkbenchWindowMode::Editor, "Editor", &SwitchToEditorMode),
        ];
        let segments = modes
            .into_iter()
            .enumerate()
            .map(|(idx, (mode, name, keys))| {
                let active = active_mode == mode;
                let dimmed = !active && mode != WorkbenchWindowMode::Surface && !self.has_threads;
                let id = format!("mode-toggle-{}", name.to_lowercase());
                let key_state = self.state.clone();
                let target_handles = handles.clone();
                let handle =
                    handles[idx]
                        .clone()
                        .tab_stop(active)
                        .tab_index(if active { 0 } else { -1 });
                h_flex()
                    .id(SharedString::from(id.clone()))
                    .debug_selector(move || id)
                    .track_focus(&handle)
                    .labeled(with_keys(name, keys, cx))
                    .aria_toggled(gpui::Toggled::from(active))
                    .aria_position_in_set(idx + 1)
                    .aria_size_of_set(MODE_ORDER.len())
                    .when(active, |el| el.aria_description("Current level"))
                    .border_1()
                    .border_color(transparent_black())
                    .focus_visible(move |s| s.border_color(palette.accent))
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
                    .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                        let mods = &ev.keystroke.modifiers;
                        if mods.control || mods.alt || mods.platform || mods.function {
                            return;
                        }
                        let target_idx = match ev.keystroke.key.as_str() {
                            "left" => (idx + MODE_ORDER.len() - 1) % MODE_ORDER.len(),
                            "right" => (idx + 1) % MODE_ORDER.len(),
                            "home" => 0,
                            "end" => MODE_ORDER.len() - 1,
                            _ => return,
                        };
                        cx.stop_propagation();
                        let target_mode = MODE_ORDER[target_idx];
                        if target_mode == active_mode {
                            return;
                        }
                        window.focus(&target_handles[target_idx], cx);
                        cx.set_global(sage_gpui_core::titlebar_slot::KeepModeToggleFocus(true));
                        key_state.update(cx, |s, cx| s.set_window_mode(target_mode, cx));
                    })
                    .on_click(picks(&self.state, move |s, _, cx| {
                        s.set_window_mode(mode, cx)
                    }))
                    .child(name)
            });
        h_flex()
            .id("mode-toggle-group")
            .debug_selector(|| "mode-toggle-group".to_owned())
            .relative()
            .role(Role::RadioGroup)
            .aria_label("Window level")
            .aria_orientation(Orientation::Horizontal)
            .flex_shrink_0()
            .h(px(28.0))
            .p(px(2.0))
            .mx(px(4.0))
            .rounded_full()
            .bg(palette.hairline)
            .border_1()
            .border_color(palette.hairline)
            .children(segments)
            .children(sage_gpui_core::walkthrough::track_walkthrough_anchor(
                sage_gpui_core::walkthrough::WalkthroughAnchor::LevelSwitch,
                cx,
            ))
    }
}

pub(super) fn render_mode_toggle(
    state: &Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    has_threads: bool,
    palette: SagePalette,
    _cx: &App,
) -> impl IntoElement {
    ModeToggle {
        state: state.clone(),
        active_mode,
        has_threads,
        palette,
    }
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
