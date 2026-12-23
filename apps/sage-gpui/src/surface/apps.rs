use gpui::{
    App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::PinnedAppRecord;

use super::page::{page_column, page_error, page_frame, page_note};
use super::rail::rail_width;
use super::row_list::row_action;
use crate::browser::{BrowserPane, format_display_url};
use crate::state::{HoveredRailPinnedApp, RightPaneLens, WorkbenchState};
use crate::theme::SagePalette;
use crate::ui::{Labeled as _, action_button, section_heading};

const THREE_COLUMNS_FROM_PX: f32 = 620.0;

pub(super) struct AppsPage {
    state: Entity<WorkbenchState>,
    pub(super) apps: Vec<PinnedAppRecord>,
    loaded_for: Option<(Option<String>, u64)>,
    error: Option<String>,
    load: Option<Task<()>>,
    _state_sub: Subscription,
}

impl AppsPage {
    pub(super) fn new(state: Entity<WorkbenchState>, cx: &mut Context<Self>) -> Self {
        let _state_sub = cx.observe(&state, |this, _, cx| this.sync(cx));
        let mut page = Self {
            state,
            apps: Vec::new(),
            loaded_for: None,
            error: None,
            load: None,
            _state_sub,
        };
        page.sync(cx);
        page
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let project = state.active_project.as_ref().map(|project| &project.id);
        let current = self
            .loaded_for
            .as_ref()
            .is_some_and(|(id, rev)| id.as_ref() == project && *rev == state.pinned_apps_rev);
        if state.window_mode != WorkbenchWindowMode::Surface || current {
            return;
        }
        let project = project.cloned();
        self.loaded_for = Some((project.clone(), state.pinned_apps_rev));
        let runtime = state.runtime.clone();
        self.load = Some(cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { runtime.pinned_apps(project.as_deref()) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.load = None;
                match loaded {
                    Ok((_, apps)) => (this.apps, this.error) = (apps, None),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn render_tile(&self, app: &PinnedAppRecord, palette: SagePalette) -> Stateful<Div> {
        let (open_state, unpin_state) = (self.state.clone(), self.state.clone());
        let (open_app, unpin_id) = (app.clone(), app.id.clone());
        let id = SharedString::from(format!("surface-app-{}", app.id));
        let selector = id.clone();
        let icon = |icon: AssetIcon, size: f32| Icon::new(icon).size(px(size));
        v_flex()
            .id(id)
            .debug_selector(move || selector.to_string())
            .h(px(122.0))
            .min_w_0()
            .pt(px(12.0))
            .pr(px(10.0))
            .pb(px(14.0))
            .pl(px(15.0))
            .rounded(px(12.0))
            .bg(palette.surface_elevated)
            .border_1()
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .hover(move |style| style.bg(palette.row_hover))
            .focus_visible(move |style| style.border_color(palette.accent))
            .labeled(format!("{} · {}", app_name(app), app.url))
            .tab_index(0)
            .on_hover(load_app_early(&self.state, app))
            .on_click(move |event, _, cx| {
                if event.click_count() <= 1 {
                    open_app_in_agent(&open_state, &open_app, cx);
                }
            })
            .child(
                h_flex()
                    .justify_between()
                    .child(icon(AssetIcon::Globe, 16.0).text_color(palette.text_secondary))
                    .child(
                        row_action(
                            format!("surface-unpin-{}", app.id),
                            AssetIcon::Pin,
                            "Unpin",
                            true,
                            palette,
                        )
                        .text_color(palette.accent_text)
                        .on_click(move |event, _, cx| {
                            cx.stop_propagation();
                            if event.click_count() <= 1 {
                                BrowserPane::unpin_app_by_id_for_state(
                                    unpin_state.clone(),
                                    unpin_id.clone(),
                                    cx,
                                );
                            }
                        }),
                    ),
            )
            .child(
                h_flex()
                    .mt(px(20.0))
                    .gap(px(7.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.5))
                            .line_height(px(20.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.text_primary)
                            .child(app_name(app)),
                    )
                    .child(
                        icon(AssetIcon::ArrowUpRight, 12.0)
                            .flex_shrink_0()
                            .text_color(palette.text_muted),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(palette.text_muted)
                    .child(format_display_url(&app.url, false)),
            )
    }
}

pub(super) fn app_name(app: &PinnedAppRecord) -> String {
    match app.title.trim() {
        "" => format_display_url(&app.url, false),
        title => title.to_owned(),
    }
}

pub(super) fn load_app_early(
    state: &Entity<WorkbenchState>,
    app: &PinnedAppRecord,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let (state, app) = (state.clone(), app.clone());
    move |hovered, _, cx| {
        let target = hovered.then(|| HoveredRailPinnedApp {
            app_id: app.id.clone(),
            url: app.url.clone(),
            origin: app.allowed_origin.clone(),
            scope: app.scope,
        });
        state.update(cx, |state, cx| {
            state.set_hovered_rail_pinned_app(target, &app.id, cx);
        });
    }
}

pub(super) fn open_app_in_agent(
    state: &Entity<WorkbenchState>,
    app: &PinnedAppRecord,
    cx: &mut App,
) {
    state.update(cx, |state, cx| {
        state.set_window_mode(WorkbenchWindowMode::Agent, cx);
        state.open_or_focus_pinned_app(app.id.clone(), app.url.clone(), app.scope, cx);
    });
}

impl Render for AppsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let palette = state.palette();
        let width =
            f32::from(window.viewport_size().width) - rail_width(state.surface_prefs.show_labels);
        let columns = if width >= THREE_COLUMNS_FROM_PX { 3 } else { 2 };
        let (browser_state, retry) = (self.state.clone(), cx.weak_entity());
        let content = if let Some(error) = &self.error {
            let message = format!("Couldn't load your apps: {error}");
            page_error("surface-apps-error", message, palette, move |cx| {
                let _ = retry.update(cx, |this, cx| {
                    this.loaded_for = None;
                    this.sync(cx);
                });
            })
        } else if self.apps.is_empty() && self.load.is_none() {
            let open_browser = action_button(
                "surface-open-browser",
                "Open browser",
                IconName::Globe,
                false,
                palette,
                move |_, _, cx| {
                    browser_state.update(cx, |state, cx| {
                        state.set_window_mode(WorkbenchWindowMode::Agent, cx);
                        state.open_right_pane_lens(RightPaneLens::NewTab, cx);
                    });
                },
            );
            v_flex()
                .items_start()
                .gap(px(12.0))
                .child(page_note(
                    "No apps yet. Pin a page in the browser and it shows up here.",
                    palette,
                ))
                .child(open_browser)
        } else {
            v_flex()
                .pt(px(30.0))
                .pb(px(24.0))
                .gap(px(12.0))
                .child(section_heading("Web apps", &palette))
                .child(
                    div()
                        .grid()
                        .grid_cols(columns)
                        .gap(px(12.0))
                        .children(self.apps.iter().map(|app| self.render_tile(app, palette))),
                )
        };
        page_frame("apps", "Apps", None::<Div>, palette).child(
            div()
                .id("surface-apps")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(page_column(content)),
        )
    }
}
