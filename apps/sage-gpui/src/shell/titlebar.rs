//! Exact `40px` workbench TitleBar shared by Surface, Agent, and Editor.

use gpui::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Styled as _, Window, WindowControlArea, canvas, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_ui_model::EditorChatPopoverMode;

use crate::platform::{TargetPlatform, titlebar_chrome};
use crate::popover::BoundsCell;
use crate::shell::{
    NewChat, OpenChatSearch, OpenSettings, ToggleRightPane, ToggleTerminal, with_keys,
};
use crate::state::{ActiveOverlay, SurfacePage, WorkbenchState};
use crate::theme::{SagePalette, sage_icon, ui_px};
use crate::ui::{Labeled as _, picks, tinted_icon};

use super::editor_menus::{ALL_TITLES_VIEWPORT, EditorMenus};
use super::notch::{Notch, NotchRoom, notch_room};
use super::titlebar_parts::{
    bar_button, history_buttons, panel_button, render_mode_toggle, render_recording_sign,
    render_window_controls, right_side_button, sidebar_button,
};

const SHRINKS_BEFORE_THE_PROJECT: f32 = 1_000.0;
const LAYOUT_BUTTONS_VIEWPORT: f32 = 860.0;

fn render_left(
    state: &Entity<WorkbenchState>,
    notch: &Entity<Notch>,
    menus: &Entity<EditorMenus>,
    left_bounds: &BoundsCell,
    room: NotchRoom,
    max_width: f32,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = snap.palette();
    let is_agent = snap.window_mode == WorkbenchWindowMode::Agent;
    let is_editor = snap.window_mode == WorkbenchWindowMode::Editor;
    let has_threads = snap.has_threads();
    let collapsed = !snap.sidebar_open();
    let shows_split = (snap
        .resolve_agent_layout_with_overrides(room.viewport, None, None)
        .1)
        .show_split;
    let is_split = snap.split_chats.is_some() && shows_split;
    let hidden_chat = (snap.split_chats.as_ref())
        .filter(|_| is_agent && !shows_split)
        .map(|pair| match &snap.active_chat_id {
            Some(active) if *active == pair.secondary_chat_id => pair.primary_chat_id.clone(),
            _ => pair.secondary_chat_id.clone(),
        });
    let project = snap
        .active_project
        .as_ref()
        .filter(|_| !is_split && !snap.is_active_project_private())
        .map(|project| project.name.clone());
    let name = if is_split {
        "2 chats".to_owned()
    } else {
        snap.thread_title(snap.active_chat_id.as_deref())
    };
    h_flex()
        .debug_selector(|| "titlebar-left".to_owned())
        .flex_1()
        .max_w(px(max_width))
        .min_w_0()
        .overflow_hidden()
        .h_full()
        .pl(px(8.0))
        .child(
            h_flex()
                .relative()
                .flex_shrink_0()
                .gap(px(2.0))
                .occlude()
                .map(|row| {
                    let mode_pill =
                        render_mode_toggle(state, snap.window_mode, has_threads, palette, cx);
                    if is_editor {
                        row.child(h_flex().w(px(28.0)).justify_center().child(sage_icon(16.0)))
                            .child(mode_pill)
                            .child(menus.clone())
                    } else {
                        row.child(sidebar_button(state, snap, palette, cx))
                            .child(mode_pill)
                            .children(history_buttons(state, snap, true, palette, cx))
                    }
                })
                .when(is_agent && collapsed, |row| {
                    row.child(
                        bar_button(
                            "titlebar-chat-search",
                            Icon::new(IconName::Search).size(px(15.0)),
                            with_keys("Search chats", &OpenChatSearch, cx),
                            palette.text_secondary,
                        )
                        .on_click(picks(state, |s, _, cx| {
                            s.show_overlay(ActiveOverlay::ChatSearch, cx);
                        })),
                    )
                    .child(
                        bar_button(
                            "titlebar-new-chat",
                            Icon::new(AssetIcon::SquarePen).size(px(15.0)),
                            with_keys("New chat", &NewChat, cx),
                            palette.text_secondary,
                        )
                        .on_click(picks(state, |s, _, cx| s.create_new_chat(cx))),
                    )
                })
                .child(track_buttons(notch, left_bounds)),
        )
        .when(is_editor, |this| {
            this.when(room.viewport >= ALL_TITLES_VIEWPORT, |row| {
                row.justify_between()
            })
            .child(
                h_flex()
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .pl(px(4.0))
                    .occlude()
                    .children(history_buttons(
                        state,
                        snap,
                        room.viewport >= LAYOUT_BUTTONS_VIEWPORT,
                        palette,
                        cx,
                    )),
            )
        })
        .when(snap.shows_first_page(), |this| {
            this.child(
                h_flex()
                    .ml(px(8.0))
                    .gap(px(7.0))
                    .text_size(ui_px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(sage_icon(14.0))
                    .child("Sage"),
            )
        })
        .when(is_agent, |this| {
            this.child(
                h_flex()
                    .debug_selector(|| "titlebar-thread".to_owned())
                    .ml(px(8.0))
                    .min_w_0()
                    .gap(px(7.0))
                    .text_size(ui_px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.text_secondary)
                    .when(is_split || project.is_some(), |row| {
                        row.child(Icon::new(IconName::Folder).size(px(14.0)).flex_shrink_0())
                    })
                    .children(project.map(|project| {
                        h_flex()
                            .min_w_0()
                            .gap(px(7.0))
                            .child(div().min_w_0().max_w(px(160.0)).truncate().child(project))
                            .child(div().text_color(palette.text_dim).child("/"))
                    }))
                    .child(
                        div()
                            .debug_selector(|| "titlebar-thread-name".to_owned())
                            .min_w(px(48.0))
                            .flex_shrink(SHRINKS_BEFORE_THE_PROJECT)
                            .truncate()
                            .when(!is_split, |name| name.text_color(palette.text_primary))
                            .child(name),
                    )
                    .children(hidden_chat.map(|chat_id| {
                        let label =
                            format!("Show the other chat: {}", snap.shown_chat_title(&chat_id));
                        let icon = Icon::new(AssetIcon::ArrowLeftRight);
                        h_flex().flex_shrink_0().occlude().child(
                            bar_button(
                                "titlebar-other-chat",
                                icon.size(px(15.0)),
                                label,
                                palette.text_secondary,
                            )
                            .on_click(picks(state, move |s, _, cx| {
                                s.select_chat(chat_id.clone(), cx);
                            })),
                        )
                    })),
            )
        })
}

fn render_right(
    state: &Entity<WorkbenchState>,
    snap: &WorkbenchState,
    palette: SagePalette,
    notch: &Entity<Notch>,
    buttons: &BoundsCell,
    viewport: f32,
    cx: &App,
) -> impl IntoElement {
    let mode = snap.window_mode;
    let shows_layout_buttons =
        mode == WorkbenchWindowMode::Editor && viewport >= LAYOUT_BUTTONS_VIEWPORT;
    let is_agent = mode == WorkbenchWindowMode::Agent;
    let in_settings =
        mode == WorkbenchWindowMode::Surface && snap.surface_page == SurfacePage::Settings;
    let right_open = snap.right_pane_open;
    let has_res = !snap.active_chat_edited_files(false).is_empty();
    let shows_new_thread =
        mode == WorkbenchWindowMode::Surface && snap.surface_page != SurfacePage::Now;
    let pane_label = if right_open {
        "Hide files & preview"
    } else {
        "Show files & preview"
    };
    let settings_label = if mode == WorkbenchWindowMode::Editor {
        gpui::SharedString::from("Sage Settings")
    } else {
        with_keys("Settings", &OpenSettings, cx)
    };
    let settings_btn = bar_button(
        "titlebar-settings",
        Icon::new(IconName::Settings).size(px(15.0)),
        settings_label,
        if in_settings {
            palette.text_primary
        } else {
            palette.text_secondary
        },
    )
    .when(in_settings, |btn| btn.bg(palette.row_hover))
    .on_click(picks(state, |s, _, cx| s.open_settings_page(cx)));
    let controls = h_flex()
        .relative()
        .flex_shrink_0()
        .h_full()
        .gap(px(4.0))
        .pr(px(4.0))
        .occlude()
        .when(snap.is_recording(), |this| {
            this.child(render_recording_sign(state, palette))
        })
        .when(shows_layout_buttons, |this| {
            let layout = bar_button(
                "titlebar-layout",
                Icon::new(AssetIcon::LayoutPanelLeft).size(px(16.0)),
                "Customize Layout…",
                palette.text_secondary,
            )
            .debug_selector(|| "titlebar-layout".into())
            .on_click(picks(state, |s, _, cx| {
                s.show_overlay(ActiveOverlay::CustomizeLayout, cx);
            }));
            let chat = snap.editor_chat().map(|(_, mode)| {
                right_side_button(
                    "titlebar-toggle-chat",
                    with_keys("Toggle chat", &ToggleRightPane, cx),
                    mode == EditorChatPopoverMode::Docked,
                    state,
                    palette,
                )
            });
            this.children((viewport >= ALL_TITLES_VIEWPORT).then_some(layout))
                .child(sidebar_button(state, snap, palette, cx))
                .child(
                    panel_button(
                        "titlebar-toggle-bottom-panel",
                        "chrome/panel-bottom.svg",
                        with_keys("Toggle Bottom Panel", &ToggleTerminal, cx),
                        snap.terminal_open,
                        palette,
                    )
                    .on_click(picks(state, |s, _, cx| s.toggle_terminal(cx))),
                )
                .children(chat)
        })
        .when(shows_new_thread, |this| {
            this.child(
                Button::new("titlebar-new-thread")
                    .ghost()
                    .compact()
                    .h(px(28.0))
                    .px(px(10.0))
                    .mr(px(4.0))
                    .rounded(px(7.0))
                    .text_size(ui_px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .labeled(with_keys("New thread", &NewChat, cx))
                    .child(tinted_icon(
                        AssetIcon::SquarePen,
                        15.0,
                        palette.text_primary,
                    ))
                    .child(div().text_color(palette.text_primary).child("New thread"))
                    .on_click(picks(state, |s, _, cx| s.create_new_chat(cx))),
            )
        })
        .when(is_agent, |this| {
            this.child(
                div()
                    .relative()
                    .child(right_side_button(
                        "titlebar-right-pane",
                        pane_label,
                        right_open,
                        state,
                        palette,
                    ))
                    .when(!right_open && has_res, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(4.0))
                                .right(px(4.0))
                                .size(px(6.0))
                                .rounded_full()
                                .bg(palette.accent),
                        )
                    }),
            )
        })
        .child(settings_btn)
        .child(track_buttons(notch, buttons));

    // Keep the outer drag area between left and right controls non-occluding so the
    // empty middle of the TitleBar remains draggable while left can grow to `title_right`.
    h_flex()
        .flex_shrink_0()
        .h_full()
        .justify_end()
        .child(controls)
}

fn track_buttons(notch: &Entity<Notch>, buttons: &BoundsCell) -> impl IntoElement {
    let (notch, buttons) = (notch.clone(), buttons.clone());
    canvas(
        move |bounds, window, cx| {
            if buttons.replace(Some(bounds)) != Some(bounds) {
                window.defer(cx, move |_, cx| notch.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Renders the `40px` TitleBar for all three levels with first-click
/// responsive Windows/Linux window controls even when the window starts unfocused.
pub(crate) fn render_titlebar(
    state: &Entity<WorkbenchState>,
    notch: &Entity<Notch>,
    menus: &Entity<EditorMenus>,
    buttons: &(BoundsCell, BoundsCell),
    window: &Window,
    cx: &App,
) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = snap.palette();
    let room = notch_room(snap, buttons, window);
    let title_right = room.title_right(notch.read(cx).count());
    let chrome = titlebar_chrome(TargetPlatform::CURRENT);
    h_flex()
        .id("sage-title-bar")
        .flex_shrink_0()
        .w_full()
        .h(px(chrome.height_px))
        .bg(palette.window)
        .pl(px(chrome.left_inset_px))
        .child(
            h_flex()
                .id("sage-title-drag-area")
                .flex_1()
                .min_w_0()
                .h_full()
                .justify_between()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |ev, window, _| {
                    // S-032: on Windows, `WindowControlArea::Drag` (`HTCAPTION`) already toggles
                    // maximize/restore natively on double-click; calling `zoom_window()` too would
                    // immediately toggle it right back.
                    if !window.default_prevented() && ev.click_count == 2 {
                        if cfg!(target_os = "macos") {
                            window.titlebar_double_click();
                        } else if !cfg!(target_os = "windows") {
                            window.zoom_window();
                        }
                    }
                })
                .child(render_left(
                    state,
                    notch,
                    menus,
                    &buttons.0,
                    room,
                    title_right - chrome.left_inset_px,
                    cx,
                ))
                .child(render_right(
                    state,
                    snap,
                    palette,
                    notch,
                    &buttons.1,
                    room.viewport,
                    cx,
                )),
        )
        .when(chrome.show_custom_window_controls, |bar| {
            bar.child(render_window_controls(state, window, palette))
        })
}
