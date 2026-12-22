//! TitleBar helpers: theme toggle, active titles,
//! centered search pill, and `[ Surface | Agent | Editor ]` level switch.

use gpui::{
    App, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Toggled,
    Window, WindowControlArea, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Icon, IconName, Sizable as _, h_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use super::close_guard;
use crate::platform::label;
use crate::state::{ActiveOverlay, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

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

pub(super) fn active_title(snap: &WorkbenchState) -> String {
    if let Some(cid) = snap.active_chat_id.as_deref() {
        if let Some(loaded) = snap.chat_pages.get(cid)
            && !loaded.page.title.as_str().trim().is_empty()
        {
            return display_chat_title(loaded.page.title.as_str());
        }
        if let Some(rail) = snap
            .all_chat_containers()
            .flat_map(|p| p.rail_chats.iter())
            .find(|c| c.id == cid)
            && !rail.title.trim().is_empty()
        {
            return display_chat_title(&rail.title);
        }
    }
    "New chat".to_owned()
}

pub(super) fn editor_command_center_label(snap: &WorkbenchState) -> String {
    match &snap.active_project {
        None => "Search files".to_owned(),
        Some(_) if snap.is_active_project_private() => "Local Scratch".to_owned(),
        Some(project) if project.name.trim().is_empty() => "Search files".to_owned(),
        Some(project) => project.name.clone(),
    }
}

const PILL_FULL_VIEWPORT_PX: f32 = 1200.0;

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

pub(super) struct SearchPill {
    pub text: String,
    pub shortcut: &'static str,
    pub opens: ActiveOverlay,
    pub icon_only: bool,
}

pub(super) fn render_search_pill(
    state: &Entity<WorkbenchState>,
    pill: SearchPill,
    window: &Window,
    palette: SagePalette,
) -> impl IntoElement {
    let SearchPill {
        text,
        shortcut,
        opens,
        icon_only,
    } = pill;
    let search_st = state.clone();
    let width = if icon_only {
        28.0
    } else if window.viewport_size().width < px(PILL_FULL_VIEWPORT_PX) {
        200.0
    } else {
        280.0
    };
    h_flex()
        .id("titlebar-command-center")
        .occlude()
        .flex_shrink_0()
        .w(px(width))
        .h(px(28.0))
        .when(!icon_only, |pill| pill.px(px(12.0)))
        .when(icon_only, |pill| pill.justify_center())
        .gap(px(6.0))
        .items_center()
        .rounded(px(8.0))
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline_strong)
        .cursor_pointer()
        .hover(move |s| s.bg(palette.fill_soft))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, _, cx| {
            search_st.update(cx, |s, cx| {
                s.overlay = Some(opens);
                cx.notify();
            });
        })
        .child(
            Icon::new(IconName::Search)
                .size(px(14.0))
                .text_color(palette.text_muted),
        )
        .labeled(format!("{text} ({shortcut})"))
        .when(!icon_only, |pill| {
            pill.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.0))
                    .text_color(palette.text_primary)
                    .child(text),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(shortcut),
            )
        })
}

pub(super) fn render_mode_toggle(
    state: &Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    has_threads: bool,
    palette: SagePalette,
) -> impl IntoElement {
    let segment =
        |id: &'static str, name: &'static str, tip: &'static str, target: WorkbenchWindowMode| {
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
                .when(active, |this| {
                    this.bg(palette.seg_active).text_color(palette.text_primary)
                })
                .when(!active, |this| {
                    this.text_color(palette.text_muted)
                        .hover(|s| s.text_color(palette.text_primary))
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
            label("Surface (Cmd+1)", "Surface (Ctrl+1)"),
            WorkbenchWindowMode::Surface,
        ))
        .child(segment(
            "mode-toggle-agent",
            "Agent",
            label("Agent (Cmd+2)", "Agent (Ctrl+2)"),
            WorkbenchWindowMode::Agent,
        ))
        .child(segment(
            "mode-toggle-editor",
            "Editor",
            label("Editor (Cmd+3)", "Editor (Ctrl+3)"),
            WorkbenchWindowMode::Editor,
        ))
}

const WINDOW_CONTROL_PX: f32 = 36.0;
pub(super) const WINDOW_CONTROLS_PX: f32 = WINDOW_CONTROL_PX * 3.0;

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
