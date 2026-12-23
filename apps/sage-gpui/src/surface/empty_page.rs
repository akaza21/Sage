use gpui::{
    Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    px,
};
use gpui_component::{IconName, v_flex};
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::{RightPaneLens, SidebarRailTab, SurfacePage, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::action_button;

pub(super) fn render_empty_page(
    page: SurfacePage,
    state: &Entity<WorkbenchState>,
    palette: SagePalette,
) -> Option<impl IntoElement> {
    let (name, title, line, action) = match page {
        SurfacePage::Now => (
            "now",
            "Now",
            "Nothing here yet. Your inbox is in Agent.",
            "Open inbox",
        ),
        SurfacePage::Threads => (
            "threads",
            "Threads",
            "Nothing here yet. Your chats are in Agent.",
            "Open chats",
        ),
        SurfacePage::Projects => (
            "projects",
            "Projects",
            "Nothing here yet. Your projects are in Agent.",
            "Open projects",
        ),
        SurfacePage::Recents => (
            "recents",
            "Recents",
            "Nothing here yet. Your recent chats are in Agent.",
            "Open recent chats",
        ),
        SurfacePage::Apps => (
            "apps",
            "Apps",
            "Nothing here yet. Your apps are in the Agent side pane.",
            "Open apps",
        ),
        SurfacePage::Settings => return None,
    };
    let state = state.clone();
    let page = div()
        .debug_selector(move || format!("surface-page-{name}"))
        .size_full()
        .px(px(24.0))
        .pt(px(66.0))
        .child(
            v_flex()
                .w_full()
                .max_w(px(780.0))
                .mx_auto()
                .items_start()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(px(30.0))
                        .line_height(px(36.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(palette.text_secondary)
                        .child(line),
                )
                .child(
                    div()
                        .debug_selector(|| "surface-open-in-agent".to_owned())
                        .child(action_button(
                            "surface-open-in-agent",
                            action,
                            IconName::ArrowRight,
                            false,
                            palette,
                            move |_, _, cx| {
                                state.update(cx, |s, cx| match page {
                                    SurfacePage::Now | SurfacePage::Threads => {
                                        s.set_sidebar_rail_tab(SidebarRailTab::Home, cx);
                                    }
                                    SurfacePage::Projects => {
                                        s.set_sidebar_rail_tab(SidebarRailTab::Projects, cx);
                                    }
                                    SurfacePage::Recents => {
                                        s.set_sidebar_rail_tab(SidebarRailTab::Recent, cx);
                                    }
                                    SurfacePage::Apps => {
                                        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
                                        s.open_right_pane_lens(RightPaneLens::NewTab, cx);
                                    }
                                    SurfacePage::Settings => {}
                                });
                            },
                        )),
                ),
        );
    Some(page)
}
