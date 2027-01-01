//! The narrow bar of the Editor: one button per side bar view, Settings at the bottom.

use std::path::Path;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, Entity, FontWeight, MouseButton, MouseDownEvent,
    Role, SharedString, Stateful, div, prelude::*, px,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_lsp::{LspActivationMode, servers_for_path};

use sage_gpui_core::file_actions::{FileMenu, MenuTarget};
use sage_gpui_core::popover::{BoundsCell, anchor_from_button_bounds, bounds_tracker};
use sage_gpui_core::runtime::LspRuntime;
use sage_gpui_core::shell_shared::keybindings::{OpenSettings, with_keys};
use sage_gpui_core::state::{EditorRailTab, WorkbenchState};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ContextMenuItem, Labeled as _, icon_button, words};

use super::active_code::resolve_doc_target;
use super::rail::{EditorRail, EditorRailEvent};
use super::symbols::lsp_bridge::NO_REMOTE_LANGUAGE_TOOLS;
use super::symbols::lsp_bridge::status_menu::{
    LspStatusMenuGlobal, LspStatusMenuOverlay, format_rss,
};

const WIDTH_PX: f32 = 44.0;
const COMPACT_WIDTH_PX: f32 = 36.0;

const VIEWS: [(EditorRailTab, &str, AssetIcon, &str); 4] = [
    (
        EditorRailTab::Explorer,
        "editor-rail-explorer",
        AssetIcon::Files,
        "Explorer",
    ),
    (
        EditorRailTab::Search,
        "editor-rail-search",
        AssetIcon::Search,
        "Search",
    ),
    (
        EditorRailTab::Git,
        "editor-rail-git",
        AssetIcon::GitBranch,
        "Source Control",
    ),
    (
        EditorRailTab::PullRequest,
        "editor-rail-pull-request",
        AssetIcon::GitPullRequest,
        "Pull Request",
    ),
];

pub(super) fn activity_bar_width(state: &WorkbenchState) -> f32 {
    if state.is_editor_option_on("workbench.activityBar.compact") {
        COMPACT_WIDTH_PX
    } else {
        WIDTH_PX
    }
}

pub fn move_side_bar_label(state: &WorkbenchState) -> &'static str {
    if state.is_editor_side_bar_right() {
        "Move Primary Side Bar Left"
    } else {
        "Move Primary Side Bar Right"
    }
}

pub(super) fn render_activity_bar(
    open_view: Option<EditorRailTab>,
    change_count: usize,
    width: f32,
    palette: SagePalette,
    cx: &mut Context<EditorRail>,
) -> Stateful<Div> {
    let is_compact = width < WIDTH_PX;
    v_flex()
        .id("editor-activity-bar")
        .debug_selector(|| "editor-activity-bar".to_owned())
        .w(px(width))
        .h_full()
        .flex_shrink_0()
        .items_center()
        .gap(px(if is_compact { 8.0 } else { 12.0 }))
        .py(px(if is_compact { 3.0 } else { 5.0 }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|_, event: &MouseDownEvent, _, cx| {
                cx.emit(EditorRailEvent::OpenFileMenu(FileMenu {
                    target: MenuTarget::ActivityBar,
                    position: event.position,
                }));
            }),
        )
        .children(VIEWS.map(|(view, id, icon, label)| {
            bar_button(id, icon, label, open_view == Some(view), palette)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_view(view, cx)))
                .when(view == EditorRailTab::Git && change_count > 0, |button| {
                    button.child(change_badge(change_count, palette))
                })
        }))
        .child(div().flex_1())
        .child(
            bar_button(
                "editor-rail-settings",
                AssetIcon::Settings,
                with_keys("Settings", &OpenSettings, cx),
                false,
                palette,
            )
            .on_click(
                cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.open_settings(cx))),
            ),
        )
}

fn bar_button(
    id: &'static str,
    icon: AssetIcon,
    label: impl Into<SharedString>,
    open: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    icon_button(id, Icon::new(icon).size(px(20.0)), label)
        .debug_selector(move || id.to_owned())
        .relative()
        .size(px(32.0))
        .rounded(px(4.0))
        .text_color(palette.text_muted)
        .hover(move |button| button.text_color(palette.text_primary))
        .when(open, |button| {
            button
                .bg(palette.row_selected)
                .text_color(palette.text_primary)
        })
}

fn change_badge(count: usize, palette: SagePalette) -> Div {
    let label: SharedString = if count > 99 {
        "99+".into()
    } else {
        count.to_string().into()
    };
    words(9.0, palette.text_inverse, label)
        .absolute()
        .bottom(px(1.0))
        .right(px(0.0))
        .min_w(px(15.0))
        .h(px(15.0))
        .px(px(4.0))
        .rounded_full()
        .bg(palette.accent)
        .flex()
        .items_center()
        .justify_center()
        .font_weight(FontWeight::SEMIBOLD)
}

pub(super) fn activity_bar_menu(
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> Vec<Vec<ContextMenuItem>> {
    let shown = state.read(cx);
    let is_compact = shown.is_editor_option_on("workbench.activityBar.compact");
    let item = |id, label, change: fn(&mut WorkbenchState, &mut Context<WorkbenchState>)| {
        let state = state.clone();
        ContextMenuItem::new(id, label, move |_, cx| state.update(cx, change))
    };
    let compact = item("bar-compact", "Compact Size", |s, cx| {
        s.toggle_editor_option("workbench.activityBar.compact", cx)
    });
    let side = if shown.sidebar_collapsed {
        "Show Primary Side Bar"
    } else {
        "Hide Primary Side Bar"
    };
    vec![
        vec![compact.keys(if is_compact { "✓" } else { "" })],
        vec![
            item("bar-move", move_side_bar_label(shown), |s, cx| {
                s.move_editor_side_bar(cx)
            }),
            item("bar-side", side, |s, cx| s.toggle_sidebar(cx)),
        ],
    ]
}

pub(super) fn render_lsp_status_pill(
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
    cx: &App,
) -> Option<AnyElement> {
    let st = state.read(cx);
    let (pid, resource) = st.active_editor_file()?;
    let mode = LspRuntime::mode_from_editor_settings(&st.editor_settings);
    if st.active_host_id().is_remote() {
        let has_tools = !servers_for_path(Path::new(&resource.relative_path)).is_empty();
        return (has_tools && mode != LspActivationMode::Off).then(|| {
            div()
                .id("editor-status-lsp")
                .px(px(6.0))
                .labeled(NO_REMOTE_LANGUAGE_TOOLS)
                .child(words(11.5, palette.text_muted, "No language tools"))
                .into_any_element()
        });
    }
    let target = resolve_doc_target(st, pid, resource)?;
    let entry = st
        .runtime
        .lsp()
        .server_status_for(Some(&target.workspace_root), target.server_id);
    let name = entry.spec.display_name;
    let rss_str = format_rss(entry.rss_bytes);
    let (label, tip, accent) = match mode {
        LspActivationMode::Off => ("LSP: Off".into(), "Language servers disabled".into(), false),
        LspActivationMode::LintOnly => ("Lint only".into(), "On-save linters only".into(), false),
        _ if entry.is_installing() => {
            let percent = entry.install_percent();
            let percent = percent.map(|p| format!(" {p}%")).unwrap_or_default();
            let label = format!("Installing {name}…{percent}");
            (label.clone(), label, true)
        }
        _ if entry.starting => (
            format!("Starting {name}…"),
            format!("Starting {name}…"),
            true,
        ),
        _ if entry.running => (
            format!("{name} · {rss_str}"),
            format!("{name} running · {rss_str}"),
            false,
        ),
        _ if entry.installed_path.is_some() && !entry.offers_install() => (
            format!("Start {name}"),
            entry
                .start_error
                .clone()
                .unwrap_or_else(|| format!("Start {name}")),
            true,
        ),
        _ => (
            format!("Install {name}"),
            entry
                .start_error
                .clone()
                .unwrap_or_else(|| format!("{name} not found (click to install or set path)")),
            true,
        ),
    };
    let (bounds, click_state, ws, id) = (
        BoundsCell::default(),
        state.clone(),
        target.workspace_root.clone(),
        target.server_id,
    );
    let click_bounds = bounds.clone();
    let menu = cx
        .try_global::<LspStatusMenuGlobal>()
        .and_then(|g| g.0.as_ref())
        .filter(|(gid, gws, _)| *gid == id && *gws == ws)
        .map(|(_, _, anchor)| LspStatusMenuOverlay {
            state: state.clone(),
            entry,
            ws: ws.clone(),
            mode,
            anchor: *anchor,
            palette,
        });
    let (border, text_col) = if accent {
        (palette.accent.opacity(0.45), palette.accent_text)
    } else {
        (gpui::transparent_black(), palette.text_secondary)
    };
    Some(
        h_flex()
            .id("editor-status-lsp")
            .debug_selector(|| "editor-status-lsp".to_owned())
            .role(Role::Button)
            .tab_index(0)
            .h(px(20.0))
            .px(px(6.0))
            .gap(px(4.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(border)
            .when(accent, |el| {
                el.bg(palette.accent_surface)
                    .text_color(palette.accent_text)
            })
            .cursor_pointer()
            .hover(move |s| s.bg(palette.row_selected).text_color(palette.text_primary))
            .focus_visible(move |s| s.border_color(palette.accent))
            .labeled(tip)
            .child(bounds_tracker(bounds))
            .child(words(11.5, text_col, label))
            .on_click(move |ev: &ClickEvent, _, cx| {
                let anchor = anchor_from_button_bounds(&click_bounds, ev.position());
                let cur = &mut cx.default_global::<LspStatusMenuGlobal>().0;
                *cur = cur.is_none().then(|| (id, ws.clone(), anchor));
                click_state.update(cx, |_, cx| cx.notify());
            })
            .children(menu)
            .into_any_element(),
    )
}
