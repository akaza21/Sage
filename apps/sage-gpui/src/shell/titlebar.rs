//! Clean `40px` workbench TitleBar matching Sage's previous layout.
//!
//! Left: Sidebar toggle (`Ctrl+B`), Back/Forward (`Alt+Left/Right`), active chat/document title.
//! Right: Overview (`Ctrl+Alt+O`), Files & preview toggle (Agent mode), D0 `[ Agent | Editor ]`.

use gpui::{
    App, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    Disableable as _, Icon, IconName, Selectable as _, Sizable as _, TitleBar, h_flex,
};
use sage_acp_protocol::lifecycle::ServerRequestState;
use sage_acp_store::ItemContent;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::UiTheme;

use crate::state::{ActiveOverlay, WorkbenchState, chat_edited_files};
use crate::theme::SagePalette;

const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

/// Toggles Dark / Light appearance, updates `gpui_component::Theme`, and persists via `SettingsStore`.
pub(crate) fn toggle_theme(state: &Entity<WorkbenchState>, window: &mut Window, cx: &mut App) {
    let next = state.update(cx, |s, cx| {
        let next = match s.theme {
            UiTheme::Light => UiTheme::Dark,
            UiTheme::Dark | UiTheme::System => UiTheme::Light,
        };
        s.theme = next;
        let mut appearance = s.runtime.settings().ui_appearance().unwrap_or_default();
        appearance.theme = next;
        let _ = s.runtime.settings().set_ui_appearance(appearance);
        cx.notify();
        next
    });
    crate::theme::apply_sage_theme(next, Some(window), cx);
}

fn active_title(snap: &WorkbenchState) -> String {
    if snap.window_mode == WorkbenchWindowMode::Editor {
        if let Some(tab) = snap
            .active_editor_tab_id
            .as_deref()
            .and_then(|id| snap.editor_tabs.iter().find(|t| t.id == id))
        {
            return tab.title.clone();
        }
        return snap
            .active_project
            .as_ref()
            .filter(|_| !snap.is_active_project_private())
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "Editor".to_owned());
    }
    if let Some(cid) = snap.active_chat_id.as_deref() {
        if let Some(loaded) = snap.chat_pages.get(cid)
            && !loaded.page.title.as_str().trim().is_empty()
        {
            return loaded.page.title.as_str().to_owned();
        }
        if let Some(rail) = snap
            .all_chat_containers()
            .flat_map(|p| p.rail_chats.iter())
            .find(|c| c.id == cid)
            && !rail.title.trim().is_empty()
        {
            return rail.title.clone();
        }
    }
    "New chat".to_owned()
}

fn overview_count(snap: &WorkbenchState) -> usize {
    let Some(loaded) = snap
        .active_chat_id
        .as_deref()
        .and_then(|cid| snap.chat_pages.get(cid))
    else {
        return 0;
    };
    let pid = snap
        .active_project
        .as_ref()
        .map(|p| p.id.as_str())
        .unwrap_or(loaded.view.project_id.as_str());
    let pending = usize::from(loaded.page.turns.as_slice().iter().any(|turn| {
        turn.items.as_slice().iter().any(|item| {
            matches!(
                item.content,
                ItemContent::PermissionRequest {
                    state: ServerRequestState::Received | ServerRequestState::Asked,
                    ..
                }
            )
        })
    }));
    chat_edited_files(pid, loaded, false, &snap.turn_changes).len()
        + pending
        + usize::from(loaded.view.cancellable_turn_id.is_some())
}

fn chrome_btn(id: &'static str, icon: IconName, size: f32, icon_px: f32, color: Hsla) -> Button {
    Button::new(id)
        .ghost()
        .small()
        .compact()
        .size(px(size))
        .rounded(px(7.0))
        .icon(Icon::new(icon).size(px(icon_px)))
        .text_color(color)
}

/// Renders the `40px` TitleBar matching Sage's previous minimal chrome.
pub(crate) fn render_titlebar(state: &Entity<WorkbenchState>, cx: &App) -> impl IntoElement {
    let snap = state.read(cx);
    let palette = SagePalette::for_ui_theme(snap.theme);
    let title = active_title(snap);
    let is_split = snap.split_chats.is_some();
    let sidebar_collapsed = snap.sidebar_collapsed;
    let can_back = snap.can_navigate_back();
    let can_fwd = snap.can_navigate_forward();
    let mode = snap.window_mode;
    let right_open = snap.right_pane_open;
    let has_res = !snap.turn_changes.is_empty();
    let ov_open = snap.overlay == Some(ActiveOverlay::Overview);
    let ov_count = overview_count(snap);

    let (side_st, back_st, fwd_st, ov_st, pane_st) = (
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
        state.clone(),
    );

    let left = h_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .pl(px(10.0))
        .child(
            h_flex()
                .flex_shrink_0()
                .items_center()
                .gap(px(2.0))
                .occlude()
                .child(
                    chrome_btn(
                        "titlebar-toggle-sidebar",
                        if sidebar_collapsed {
                            IconName::PanelLeftOpen
                        } else {
                            IconName::PanelLeftClose
                        },
                        30.0,
                        16.0,
                        palette.text_secondary,
                    )
                    .tooltip(format!("Toggle sidebar ({MOD_KEY}+B)"))
                    .on_click(move |_, _, cx| {
                        side_st.update(cx, |s, cx| {
                            s.sidebar_collapsed = !s.sidebar_collapsed;
                            cx.notify();
                        });
                    }),
                )
                .child(
                    chrome_btn(
                        "titlebar-nav-back",
                        IconName::ArrowLeft,
                        28.0,
                        14.0,
                        palette.text_muted,
                    )
                    .disabled(!can_back)
                    .tooltip("Back (Alt+Left)")
                    .on_click(move |_, _, cx| back_st.update(cx, |s, cx| s.navigate_back(cx))),
                )
                .child(
                    chrome_btn(
                        "titlebar-nav-forward",
                        IconName::ArrowRight,
                        28.0,
                        14.0,
                        palette.text_muted,
                    )
                    .disabled(!can_fwd)
                    .tooltip("Forward (Alt+Right)")
                    .on_click(move |_, _, cx| fwd_st.update(cx, |s, cx| s.navigate_forward(cx))),
                ),
        )
        .child(
            div()
                .ml(px(8.0))
                .min_w_0()
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.text_secondary)
                .truncate()
                .child(if is_split {
                    format!("{title} · Split (2 chats)")
                } else {
                    title
                }),
        );

    let right = h_flex()
        .flex_shrink_0()
        .h_full()
        .items_center()
        .gap(px(4.0))
        .pr_2()
        .occlude()
        .when(mode == WorkbenchWindowMode::Agent, |this| {
            this.child(
                div()
                    .relative()
                    .child(
                        chrome_btn(
                            "titlebar-overview",
                            IconName::LayoutDashboard,
                            30.0,
                            15.0,
                            if ov_open {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            },
                        )
                        .selected(ov_open)
                        .tooltip(format!("Overview ({MOD_KEY}+Alt+O)"))
                        .on_click(move |_, _, cx| {
                            ov_st.update(cx, |s, cx| {
                                s.overlay = if s.overlay == Some(ActiveOverlay::Overview) {
                                    None
                                } else {
                                    Some(ActiveOverlay::Overview)
                                };
                                cx.notify();
                            });
                        }),
                    )
                    .when(ov_count > 0, |wrap| {
                        wrap.child(
                            div()
                                .absolute()
                                .top(px(2.0))
                                .right(px(2.0))
                                .min_w(px(13.0))
                                .h(px(13.0))
                                .px(px(3.0))
                                .rounded_full()
                                .bg(palette.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(9.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_inverse)
                                .child(ov_count.to_string()),
                        )
                    }),
            )
            .child(
                div()
                    .relative()
                    .child(
                        chrome_btn(
                            "titlebar-right-pane",
                            if right_open {
                                IconName::PanelRightClose
                            } else {
                                IconName::PanelRightOpen
                            },
                            30.0,
                            16.0,
                            if right_open {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            },
                        )
                        .selected(right_open)
                        .tooltip(if right_open {
                            "Hide files & preview"
                        } else {
                            "Show files & preview"
                        })
                        .on_click(move |_, _, cx| {
                            pane_st.update(cx, |s, cx| {
                                s.right_pane_open = !s.right_pane_open;
                                if !s.right_pane_open {
                                    s.right_pane_expanded = false;
                                }
                                cx.notify();
                            });
                        }),
                    )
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
        .child(render_mode_toggle(state, mode, palette));

    TitleBar::new()
        .h(px(40.0))
        .bg(palette.window)
        .border_b_0()
        .child(left)
        .child(right)
}

fn render_mode_toggle(
    state: &Entity<WorkbenchState>,
    active_mode: WorkbenchWindowMode,
    palette: SagePalette,
) -> impl IntoElement {
    let pill = |id: &'static str, label: &'static str, target: WorkbenchWindowMode| {
        let active = active_mode == target;
        let st = state.clone();
        h_flex()
            .id(id)
            .h(px(24.0))
            .items_center()
            .px(px(12.0))
            .rounded(px(6.0))
            .text_size(px(12.5))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .when(active, |this| {
                this.bg(palette.row_selected)
                    .text_color(palette.text_primary)
            })
            .when(!active, |this| {
                this.text_color(palette.text_muted)
                    .hover(|s| s.text_color(palette.text_primary))
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(move |_, _, cx| st.update(cx, |s, cx| s.set_window_mode(target, cx)))
            .child(label)
    };
    h_flex()
        .flex_shrink_0()
        .items_center()
        .p(px(2.0))
        .mx(px(4.0))
        .rounded(px(8.0))
        .bg(palette.row_hover)
        .border_1()
        .border_color(palette.hairline)
        .child(pill(
            "mode-toggle-agent",
            "Agent",
            WorkbenchWindowMode::Agent,
        ))
        .child(pill(
            "mode-toggle-editor",
            "Editor",
            WorkbenchWindowMode::Editor,
        ))
}
