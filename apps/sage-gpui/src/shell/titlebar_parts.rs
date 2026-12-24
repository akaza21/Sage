//! TitleBar helpers: theme toggle, active titles,
//! and `[ Surface | Agent | Editor ]` level switch.

use gpui::{
    App, Context, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Toggled,
    Window, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::EditorChatPopoverMode;
use sage_workbench_store::UiTheme;

use super::close_guard;
use crate::shell::{
    NavigateBack, NavigateForward, SwitchToAgentMode, SwitchToEditorMode, SwitchToSurface,
    ToggleRightPane, ToggleSidebar, with_keys,
};
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

pub(super) const SHRINKS_BEFORE_THE_PROJECT: f32 = 1_000.0;

/// Toggles Dark / Light appearance, updates `gpui_component::Theme`, and persists via `SettingsStore`.
pub(crate) fn toggle_theme(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    state.update(cx, |s, cx| {
        let next = match s.theme {
            UiTheme::Light => UiTheme::Dark,
            UiTheme::Dark | UiTheme::System => UiTheme::Light,
        };
        let preset = s.dark_preset;
        s.set_theme_and_preset(next, preset, Some(window), cx);
    });
}

/// Normalizes an internal chat title for clean user-facing display across the
/// TitleBar, Chat pane header, Archive view, Search Chats, and Sidebar rows (strips
/// `"Chat: "` prefix and replaces empty / bare `"Chat"` placeholders with `"New chat"`).
pub fn display_chat_title(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix("Chat:")
        .or_else(|| trimmed.strip_prefix("chat:"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if stripped.is_empty() || stripped.eq_ignore_ascii_case("Chat") {
        "New chat".to_owned()
    } else {
        stripped.to_owned()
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

/// Optical-size-preserving icon button for the `40px` TitleBar (`28×28`, `rounded(7)`)
/// using `gpui_component::Button` managed tooltips so labels never stick after click/leave.
pub(super) fn chrome_icon_btn(
    id: &'static str,
    icon: Icon,
    color: Hsla,
    selected: bool,
    disabled: bool,
    tooltip: impl Into<SharedString>,
    palette: SagePalette,
) -> Button {
    Button::new(id)
        .ghost()
        .compact()
        .p_0()
        .size(px(28.0))
        .rounded(px(7.0))
        .when(selected, |b| b.bg(palette.row_hover))
        .disabled(disabled)
        .labeled(tooltip)
        .child(icon.text_color(color))
}

pub(super) fn svg_chrome_btn(
    id: &'static str,
    svg_path: &'static str,
    icon_px: f32,
    selected: bool,
    tooltip: impl Into<SharedString>,
    palette: SagePalette,
) -> Button {
    let color = if selected {
        palette.text_primary
    } else {
        palette.text_secondary
    };
    chrome_icon_btn(
        id,
        Icon::empty().path(svg_path).size(px(icon_px)),
        color,
        selected,
        false,
        tooltip,
        palette,
    )
}

pub(super) fn layout_button(state: &Entity<WorkbenchState>, palette: SagePalette) -> Button {
    let state = state.clone();
    chrome_icon_btn(
        "titlebar-layout",
        Icon::new(AssetIcon::LayoutPanelLeft).size(px(16.0)),
        palette.text_secondary,
        false,
        false,
        "Customize Layout…",
        palette,
    )
    .debug_selector(|| "titlebar-layout".into())
    .on_click(move |_, _, cx| {
        state.update(cx, |s, cx| {
            s.overlay = Some(ActiveOverlay::CustomizeLayout);
            cx.notify();
        });
    })
}

pub(super) fn sidebar_button(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    cx: &App,
) -> Button {
    let state = state.clone();
    let open = snap.sidebar_open();
    let icon = if open {
        "chrome/panel-left-open-filled.svg"
    } else {
        "chrome/panel-left.svg"
    };
    svg_chrome_btn(
        "titlebar-toggle-sidebar",
        icon,
        16.0,
        open,
        with_keys("Toggle sidebar", &ToggleSidebar, cx),
        palette,
    )
    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_sidebar(cx)))
}

pub(super) const fn right_side_icon(open: bool) -> &'static str {
    if open {
        "chrome/panel-right-open-filled.svg"
    } else {
        "chrome/panel-right-close.svg"
    }
}

pub(super) fn chat_button(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    cx: &App,
) -> Option<Button> {
    let (_, mode) = snap.editor_chat()?;
    let state = state.clone();
    let open = mode == EditorChatPopoverMode::Docked;
    Some(
        svg_chrome_btn(
            "titlebar-toggle-chat",
            right_side_icon(open),
            16.0,
            open,
            with_keys("Toggle chat", &ToggleRightPane, cx),
            palette,
        )
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_right_side(cx))),
    )
}

pub(super) fn history_buttons(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    shows_forward: bool,
    palette: SagePalette,
    cx: &App,
) -> impl Iterator<Item = Button> + use<> {
    let button = |id, icon, tip, possible, go: fn(&mut WorkbenchState, &mut Context<_>)| {
        let state = state.clone();
        let color = if possible {
            palette.text_secondary
        } else {
            palette.text_muted
        };
        let icon = Icon::new(icon).size(px(15.0));
        chrome_icon_btn(id, icon, color, false, !possible, tip, palette).when(possible, |button| {
            button.on_click(move |_, _, cx| state.update(cx, go))
        })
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
    let state = state.clone();
    h_flex()
        .debug_selector(|| "titlebar-recording".into())
        .flex_shrink_0()
        .h(px(28.0))
        .pl(px(10.0))
        .pr(px(3.0))
        .gap(px(6.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.danger_surface)
        .text_size(px(12.0))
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
                        .on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| s.stop_dictation_keeping_words(cx));
                        }),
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
    let segment =
        |id: &'static str, name: &'static str, tip: SharedString, target: WorkbenchWindowMode| {
            let active = active_mode == target;
            let dimmed = !active && target != WorkbenchWindowMode::Surface && !has_threads;
            let st = state.clone();
            h_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .labeled(tip)
                .aria_toggled(if active {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .h(px(24.0))
                .items_center()
                .px(px(10.0))
                .rounded_full()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .text_color(palette.text_muted)
                .hover(|s| s.text_color(palette.text_primary))
                .when(active, |this| {
                    this.bg(palette.seg_active).text_color(palette.text_primary)
                })
                .when(dimmed, |this| this.opacity(0.45))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |_, _, cx| st.update(cx, |s, cx| s.set_window_mode(target, cx)))
                .child(name)
        };
    h_flex()
        .flex_shrink_0()
        .h(px(28.0))
        .items_center()
        .p(px(2.0))
        .mx(px(4.0))
        .rounded_full()
        .bg(palette.hairline)
        .border_1()
        .border_color(palette.hairline)
        .child(segment(
            "mode-toggle-surface",
            "Surface",
            with_keys("Surface", &SwitchToSurface, cx),
            WorkbenchWindowMode::Surface,
        ))
        .child(segment(
            "mode-toggle-agent",
            "Agent",
            with_keys("Agent", &SwitchToAgentMode, cx),
            WorkbenchWindowMode::Agent,
        ))
        .child(segment(
            "mode-toggle-editor",
            "Editor",
            with_keys("Editor", &SwitchToEditorMode, cx),
            WorkbenchWindowMode::Editor,
        ))
}

const WINDOW_CONTROL_PX: f32 = 36.0;

pub(super) fn render_window_controls(
    state: &Entity<WorkbenchState>,
    window: &Window,
    palette: SagePalette,
) -> impl IntoElement {
    let supported = window.window_controls();
    let maximized = window.is_maximized();
    let close_st = state.clone();

    let ctrl_btn = |id: &'static str,
                    label: &'static str,
                    icon: IconName,
                    area: WindowControlArea,
                    danger: bool| {
        let hover_bg = if danger {
            palette.danger
        } else {
            palette.row_hover
        };
        let hover_fg = if danger {
            gpui::white()
        } else {
            palette.text_primary
        };
        h_flex()
            .id(id)
            .role(gpui::Role::Button)
            .aria_label(label)
            .w(px(WINDOW_CONTROL_PX))
            .h_full()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(palette.text_secondary)
            .hover(move |s| s.bg(hover_bg).text_color(hover_fg))
            .when(cfg!(target_os = "windows"), |d| d.window_control_area(area))
            .when(
                !cfg!(target_os = "windows") || !matches!(area, WindowControlArea::Max),
                |d| d.on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default()),
            )
            .child(Icon::new(icon).small())
    };

    h_flex()
        .id("window-controls")
        .flex_shrink_0()
        .h_full()
        .items_center()
        .occlude()
        .when(supported.minimize, |row| {
            row.child(
                ctrl_btn(
                    "win-ctrl-minimize",
                    "Minimize",
                    IconName::WindowMinimize,
                    WindowControlArea::Min,
                    false,
                )
                .on_click(|_, window, cx| {
                    cx.stop_propagation();
                    window.minimize_window();
                }),
            )
        })
        .when(supported.maximize, |row| {
            let (label, icon) = if maximized {
                ("Restore", IconName::WindowRestore)
            } else {
                ("Maximize", IconName::WindowMaximize)
            };
            row.child(
                // S-032: on Windows, `gpui-pre-windows`'s `window.zoom_window()` only calls
                // `SW_MAXIMIZE` and never restores, whereas native `WindowControlArea::Max`
                // (`HTMAXBUTTON`) toggles `SW_NORMAL` / `SW_MAXIMIZE` properly when left unhandled.
                ctrl_btn(
                    "win-ctrl-maximize",
                    label,
                    icon,
                    WindowControlArea::Max,
                    false,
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
            ctrl_btn(
                "win-ctrl-close",
                "Close",
                IconName::WindowClose,
                WindowControlArea::Close,
                true,
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                close_guard::handle_window_should_close(&close_st, window, cx);
            }),
        )
}
