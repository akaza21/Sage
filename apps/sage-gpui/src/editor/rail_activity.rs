//! The narrow bar of the Editor: one button per side bar view, Settings at the bottom.

use gpui::{
    App, Context, Div, Entity, FontWeight, MouseButton, MouseDownEvent, SharedString, Stateful,
    div, prelude::*, px,
};
use gpui_component::{Icon, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::file_actions::{FileMenu, MenuTarget};
use crate::shell::{OpenSettings, with_keys};
use crate::state::{EditorRailTab, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{ContextMenuItem, icon_button};

use super::rail::{EditorRail, EditorRailEvent};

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

pub(crate) fn move_side_bar_label(state: &WorkbenchState) -> &'static str {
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
            .on_click(cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| s.open_settings(cx));
            })),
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
    div()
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
        .text_size(px(9.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.text_inverse)
        .child(label)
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
    let compact = item("bar-compact", "Compact Size", |state, cx| {
        state.toggle_editor_option("workbench.activityBar.compact", cx);
    });
    let side = if shown.sidebar_collapsed {
        "Show Primary Side Bar"
    } else {
        "Hide Primary Side Bar"
    };
    vec![
        vec![compact.keys(if is_compact { "✓" } else { "" })],
        vec![
            item("bar-move", move_side_bar_label(shown), |state, cx| {
                state.move_editor_side_bar(cx);
            }),
            item("bar-side", side, |state, cx| state.toggle_sidebar(cx)),
        ],
    ]
}
