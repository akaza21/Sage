//! Pinned-app tiles in the `48px` left icon rail (`A2`, `T1.5`):
//! `34×34px` `.group` wrapper with non-nested `14×14px` top-right hover/focus-visible `X` unpin
//! control, click isolation, and cycle-free hover pre-warm signal to `WorkbenchState`.

use std::collections::HashMap;

use gpui::{
    AnyElement, Entity, FocusHandle, FontWeight, InteractiveElement as _, IntoElement as _,
    KeyDownEvent, MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName};
use sage_workbench_store::PinnedAppRecord;

use crate::browser::{BrowserPane, format_display_url};
use crate::state::{ActiveOverlay, HoveredRailPinnedApp, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::Labeled as _;

pub(super) fn sync_pinned_unpin_focus(
    handles: &mut HashMap<String, FocusHandle>,
    pinned_apps: &[PinnedAppRecord],
    cx: &mut gpui::Context<super::AgentSidebar>,
) {
    handles.retain(|id, _| pinned_apps.iter().take(3).any(|a| a.id == *id));
    for app in pinned_apps.iter().take(3) {
        handles
            .entry(app.id.clone())
            .or_insert_with(|| cx.focus_handle());
    }
}

pub(super) fn render_rail_pinned_apps(
    state: &Entity<WorkbenchState>,
    pinned_apps: &[PinnedAppRecord],
    unpin_focus: &HashMap<String, FocusHandle>,
    palette: SagePalette,
    window: &Window,
) -> Vec<AnyElement> {
    pinned_apps
        .iter()
        .take(3)
        .map(|app| {
            let group_name = SharedString::from(format!("grp-rail-app-{}", app.id));
            let wrap_id = format!("rail-app-wrap-{}", app.id);
            let wrap_dbg = wrap_id.clone();
            let app_btn_id = format!("rail-app-{}", app.id);
            let app_btn_dbg = app_btn_id.clone();
            let unpin_id = format!("rail-app-unpin-{}", app.id);
            let unpin_dbg = unpin_id.clone();

            let display_name = {
                let t = app.title.trim();
                if t.is_empty() {
                    format_display_url(&app.url, false)
                } else {
                    t.to_owned()
                }
            };
            let initial = display_name
                .chars()
                .next()
                .unwrap_or('A')
                .to_ascii_uppercase()
                .to_string();
            let tip: SharedString = format!("{display_name} · {}", app.url).into();
            let unpin_label = format!("Unpin {display_name}");

            let (open_st, hover_st, unpin_click_st, unpin_key_st) =
                (state.clone(), state.clone(), state.clone(), state.clone());
            let (open_id, open_url, open_scope) = (app.id.clone(), app.url.clone(), app.scope);
            let (hover_id, hover_url, hover_origin, hover_scope) = (
                app.id.clone(),
                app.url.clone(),
                app.allowed_origin.clone(),
                app.scope,
            );
            let unpin_click_id = app.id.clone();
            let unpin_key_id = app.id.clone();

            let fh = unpin_focus.get(&app.id).cloned();
            let unpin_focused = fh.as_ref().is_some_and(|f| f.is_focused(window));

            div()
                .id(SharedString::from(wrap_id))
                .debug_selector(move || wrap_dbg.clone())
                .group(group_name.clone())
                .relative()
                .size(px(34.0))
                .flex()
                .items_center()
                .justify_center()
                .on_hover(move |hovered: &bool, _, cx| {
                    let target = hovered.then(|| HoveredRailPinnedApp {
                        app_id: hover_id.clone(),
                        url: hover_url.clone(),
                        origin: hover_origin.clone(),
                        scope: hover_scope,
                    });
                    let src_id = hover_id.clone();
                    hover_st.update(cx, |s, cx| {
                        s.set_hovered_rail_pinned_app(target, &src_id, cx);
                    });
                })
                .child(
                    Button::new(SharedString::from(app_btn_id))
                        .debug_selector(move || app_btn_dbg.clone())
                        .ghost()
                        .compact()
                        .p_0()
                        .size(px(30.0))
                        .rounded(px(8.0))
                        .bg(palette.row_hover)
                        .border_1()
                        .border_color(palette.hairline)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_secondary)
                        .labeled(tip)
                        .child(initial)
                        .on_click(move |_, _, cx| {
                            let (aid, url) = (open_id.clone(), open_url.clone());
                            open_st.update(cx, |s, cx| {
                                if s.overlay == Some(ActiveOverlay::SettingsModal) {
                                    s.overlay = None;
                                }
                                s.open_or_focus_pinned_app(aid, url, open_scope, cx);
                            });
                        }),
                )
                .child(
                    div()
                        .id(SharedString::from(unpin_id))
                        .debug_selector(move || unpin_dbg.clone())
                        .absolute()
                        .top_0()
                        .right_0()
                        .size(px(14.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .bg(palette.surface_elevated)
                        .border_1()
                        .border_color(if unpin_focused {
                            palette.accent
                        } else {
                            palette.hairline_strong
                        })
                        .text_color(palette.text_secondary)
                        .opacity(if unpin_focused { 1.0 } else { 0.0 })
                        .group_hover(group_name, |s| s.opacity(1.0))
                        .hover(move |s| {
                            s.bg(palette.danger)
                                .border_color(palette.danger)
                                .text_color(gpui::white())
                        })
                        .when_some(fh, |d, handle| d.track_focus(&handle).tab_index(0))
                        .labeled(unpin_label)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            BrowserPane::unpin_app_by_id_for_state(
                                unpin_click_st.clone(),
                                unpin_click_id.clone(),
                                cx,
                            );
                        })
                        .on_key_down(move |ev: &KeyDownEvent, _, cx| {
                            let k = ev.keystroke.key.as_str();
                            if k.eq_ignore_ascii_case("enter") || k == "space" || k == " " {
                                cx.stop_propagation();
                                BrowserPane::unpin_app_by_id_for_state(
                                    unpin_key_st.clone(),
                                    unpin_key_id.clone(),
                                    cx,
                                );
                            }
                        })
                        .child(Icon::new(IconName::Close).size(px(8.5))),
                )
                .into_any_element()
        })
        .collect()
}
