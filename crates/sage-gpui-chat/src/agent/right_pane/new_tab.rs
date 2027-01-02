//! New tab launcher (`F2`, `F5`): "Search files or enter a URL" box, "Open" equal-size tiles
//! with small top-left glyph and label below, Pinned Apps, and Active chats.

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, deferred, div,
    prelude::*, px,
};
use gpui_component::input::Input;
use gpui_component::scroll::Scrollbar;
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use sage_gpui_core::browser::keys::{BROWSER_TAB_KEY_CONTEXT, BrowserNewTab};
use sage_gpui_core::browser::{COMMON_DEV_PORTS, cached_local_dev_servers};
use sage_gpui_core::popover::popover_surface;
use sage_gpui_core::state::{AgentRightPaneMode, RightPaneLens, WorkbenchState};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{KeyboardStop as _, follow_keyboard, tinted_icon, words};

use super::AgentRightPane;
use super::loaders::search_pill;
use super::new_tab_lists::{render_new_tab_suggestions, render_pinned_apps};

const NEW_TAB_PAD_X: f32 = 24.0;
const NEW_TAB_MAX_W: f32 = 580.0;
const TILE_MIN_W: f32 = 104.0;
const TILE_GAP: f32 = 10.0;

/// O-1: equal "Open" tile columns for the pane's resolved width — five across when
/// they fit, otherwise a balanced 3 + 2 or 2 + 2 + 1 grid, never a stretched last tile.
fn tile_columns(s: &WorkbenchState, viewport_w: f32) -> u16 {
    let (sidebar_w, plan) = s.resolve_agent_layout_with_overrides(viewport_w, None, None);
    let pane_w = match plan.right_mode {
        AgentRightPaneMode::Inline { width } | AgentRightPaneMode::OverlaySheet { width } => width,
        AgentRightPaneMode::Expanded | AgentRightPaneMode::Hidden => viewport_w - sidebar_w,
    };
    let tiles_w = (pane_w - 2.0 * NEW_TAB_PAD_X).min(NEW_TAB_MAX_W);
    let fits = |cols: f32| tiles_w >= cols * TILE_MIN_W + (cols - 1.0) * TILE_GAP;
    if fits(5.0) {
        5
    } else if fits(3.0) {
        3
    } else {
        2
    }
}

fn section(label: &'static str, gap: f32, content: impl IntoElement, p: &SagePalette) -> Div {
    v_flex()
        .w_full()
        .max_w(px(NEW_TAB_MAX_W))
        .mx_auto()
        .gap(px(gap))
        .child(words(12.5, p.text_secondary, label).font_weight(FontWeight::MEDIUM))
        .child(content)
}

pub(super) fn render_new_tab(
    pane: &AgentRightPane,
    p: &SagePalette,
    window: &Window,
    cx: &Context<AgentRightPane>,
) -> AnyElement {
    let tile = |id: &'static str, icon: AssetIcon, label: &'static str, lens| {
        v_flex()
            .id(id)
            .debug_selector(move || id.into())
            .min_w_0()
            .h(px(82.0))
            .p(px(14.0))
            .justify_between()
            .rounded(px(12.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .cursor_pointer()
            .hover(|h| h.bg(p.row_hover))
            .button_stop(label, p)
            .on_click(cx.listener(move |pane, _, _, cx| pane.open_tile(lens, cx)))
            .child(tinted_icon(icon, 16.0, p.text_secondary))
            .child(
                words(12.5, p.text_primary, label)
                    .font_weight(FontWeight::MEDIUM)
                    .truncate(),
            )
    };
    let terminal = Some(RightPaneLens::Terminal);
    let artifacts = Some(RightPaneLens::Artifacts);
    let columns = tile_columns(pane.state.read(cx), f32::from(window.viewport_size().width));
    let tiles = div().grid().grid_cols(columns).gap(px(TILE_GAP)).children([
        tile(
            "rp-nt-term",
            AssetIcon::SquareTerminal,
            "Terminal",
            terminal,
        ),
        tile(
            "rp-nt-files",
            AssetIcon::FolderOpen,
            "Files",
            Some(RightPaneLens::Files),
        ),
        tile(
            "rp-nt-changes",
            AssetIcon::FileDiff,
            "Changes",
            Some(RightPaneLens::Changes),
        ),
        tile("rp-nt-browser", AssetIcon::Globe, "Browser", None),
        tile(
            "rp-nt-art",
            AssetIcon::LayoutDashboard,
            "Artifacts",
            artifacts,
        ),
    ]);
    let servers = pane.detected_dev_ports.iter().map(|port| {
        let address = format!("localhost:{port}");
        let url = format!("http://{address}");
        h_flex()
            .id(SharedString::from(format!("rp-nt-dev-{port}")))
            .h(px(28.0))
            .px(px(10.0))
            .gap(px(6.0))
            .rounded(px(7.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .cursor_pointer()
            .hover(|h| h.bg(p.row_hover))
            .button_stop(address.clone(), p)
            .on_click(cx.listener(move |pane, _, window, cx| {
                pane.open_browser_url(url.clone(), window, cx);
            }))
            .child(tinted_icon(IconName::Globe, 12.0, p.accent))
            .child(words(12.0, p.text_primary, address))
    });
    let servers = h_flex().flex_wrap().gap(px(6.0)).children(servers);
    let has_servers = !pane.detected_dev_ports.is_empty();
    let pinned = render_pinned_apps(&pane.pinned_apps_cache, p, cx);
    let has_pinned = !pane.pinned_apps_cache.is_empty();
    let url_input = Input::new(&pane.new_tab_url_input)
        .small()
        .text_size(ui_px(13.0));
    let hits = render_new_tab_suggestions(pane, p, cx);
    let (recent, found) = if pane.new_tab_query(cx).is_empty() {
        (hits, None)
    } else {
        (None, hits)
    };
    let over_tiles = found.map(|found| {
        let list = popover_surface(p).w_full().p(px(4.0)).child(found);
        let place = div().absolute().top(px(46.0)).left_0().right_0();
        deferred(place.child(list)).with_priority(2)
    });
    let search = div()
        .relative()
        .w_full()
        .max_w(px(NEW_TAB_MAX_W))
        .mx_auto()
        .on_key_down(cx.listener(|pane, event: &KeyDownEvent, _, cx| {
            match event.keystroke.key.to_ascii_lowercase().as_str() {
                "down" => pane.step_new_tab_search(1, cx),
                "up" => pane.step_new_tab_search(-1, cx),
                "escape" => pane.close_new_tab_suggestions(cx),
                _ => return,
            }
            cx.stop_propagation();
        }))
        .child(
            search_pill(url_input, 14.0, p)
                .id("rp-nt-search-box")
                .debug_selector(|| "rp-nt-search-box".into())
                .h(px(40.0))
                .px(px(14.0))
                .gap(px(8.0))
                .border_color(p.hairline_strong),
        )
        .children(over_tiles);
    let content = v_flex()
        .px(px(NEW_TAB_PAD_X))
        .py(px(28.0))
        .gap(px(22.0))
        .child(search)
        .child(section("Open", 10.0, tiles, p))
        .children(has_servers.then(|| section("Running local servers", 6.0, servers, p)))
        .children(has_pinned.then(|| section("Pinned Apps", 6.0, pinned, p)))
        .children(recent.map(|recent| {
            let recent = recent.on_any_mouse_down(|_, _, cx| cx.stop_propagation());
            section("Recent Pages", 6.0, recent, p)
        }));
    let scroll = &pane.new_tab_search.scroll;
    div()
        .key_context(BROWSER_TAB_KEY_CONTEXT)
        .on_action(cx.listener(|pane, _: &BrowserNewTab, _, cx| pane.open_tile(None, cx)))
        .relative()
        .flex_1()
        .min_h_0()
        .child(follow_keyboard(
            v_flex().size_full().child(content),
            "rp-newtab-scroll",
            scroll,
        ))
        .child(Scrollbar::vertical(scroll))
        .into_any_element()
}

impl AgentRightPane {
    fn open_tile(&mut self, lens: Option<RightPaneLens>, cx: &mut Context<Self>) {
        if lens == Some(RightPaneLens::Terminal) {
            self.terminal_dock.update(cx, |dock, cx| dock.open_tab(cx));
        }
        self.state.update(cx, |state, cx| match lens {
            Some(lens) => state.open_right_pane_lens(lens, cx),
            None => _ = state.open_new_browser_tab(None, cx),
        });
    }

    pub(super) fn probe_dev_servers_async(&mut self, cx: &mut Context<Self>) {
        if self.dev_probe_task.is_some() {
            return;
        }
        self.dev_probe_task = Some(cx.spawn(async move |this, cx| {
            let ports =
                cx.background_spawn(async { cached_local_dev_servers(COMMON_DEV_PORTS, false) });
            let ports = ports.await;
            let _ = this.update(cx, |pane, cx| {
                pane.dev_probe_task = None;
                if pane.detected_dev_ports != ports {
                    pane.detected_dev_ports = ports;
                    cx.notify();
                }
            });
        }));
    }
}
