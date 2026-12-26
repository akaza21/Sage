use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, Role, SharedString, Size, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, anchored, black, deferred, div, point, prelude::FluentBuilder as _, px,
    transparent_black,
};
use gpui_base::FocusTrapElement as _;
use gpui_component::input::Input;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, IconNamed, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_workbench_store::SavedThreadView;

use super::super::ThreadsPage;
use super::super::board::Grouping;
use super::super::filter::{HostFilter, ProjectFilter};
use super::super::menus::OpenMenu;
use super::Rename;
use crate::popover::{popover_surface, render_anchored_popover};
use crate::shell::DismissOverlay;
use crate::theme::SagePalette;
use crate::ui::{action_button, confirm_buttons, icon_button};

const DIALOG_PX: f32 = 578.0;
const DIALOG_TOP_PX: f32 = 182.0;
const VIEWS_PX: f32 = 310.0;

impl ThreadsPage {
    fn describe_filters(&self, view: &SavedThreadView) -> String {
        let project = ProjectFilter::from_saved(view.project.as_deref());
        let host = HostFilter::from_saved(view.host_filter.as_deref());
        let mut filters = format!("{} · {}", view.status, self.table.project_name(&project));
        if host != HostFilter::All {
            filters.push_str(&format!(" · {}", self.table.host_filter_name(&host)));
        }
        if view.has_pull_request {
            filters.push_str(" · Has pull request");
        }
        if !view.query.is_empty() {
            filters.push_str(&format!(" · “{}”", view.query));
        }
        filters
    }

    pub(in super::super) fn render_saved_views(
        &self,
        page: Size<Pixels>,
        palette: &SagePalette,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = *palette;
        let viewport = window.viewport_size();
        let width = DIALOG_PX.min(f32::from(page.width) - 32.0);
        let left = (f32::from(page.width) - width) / 2.0;
        let top = DIALOG_TOP_PX.min(f32::from(page.height) * 0.2);
        let name = self.saved_views.name.read(cx).value();
        let current = self.describe_filters(&self.current_view(name.to_string(), cx));
        let retry = cx.weak_entity();
        let card = popover_surface(&palette)
            .id("saved-views")
            .w(px(width))
            .role(Role::Dialog)
            .aria_label("Saved views")
            .p_0()
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                if !this.stop_asking(window, cx) {
                    cx.propagate();
                }
            }))
            .child(
                h_flex()
                    .h(px(48.0))
                    .pl(px(22.0))
                    .pr(px(14.0))
                    .items_center()
                    .justify_between()
                    .text_size(px(14.0))
                    .font_semibold()
                    .text_color(palette.text_primary)
                    .child("Saved views")
                    .child(
                        dialog_icon_button(
                            "saved-views-close".into(),
                            IconName::Close,
                            "Close",
                            palette,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_menu(cx);
                        })),
                    ),
            )
            .child(
                v_flex()
                    .px(px(16.0))
                    .pb(px(16.0))
                    .child(self.render_view_rows(palette, cx))
                    .children(self.saved_views.error.clone().map(|error| {
                        div()
                            .mt(px(12.0))
                            .text_size(px(12.0))
                            .text_color(palette.danger)
                            .child(error)
                    }))
                    .when(self.saved_views.can_retry(), |body| {
                        body.child(
                            action_button(
                                "saved-views-retry",
                                "Try again",
                                IconName::Undo2,
                                false,
                                palette,
                                move |_, window, cx| {
                                    let _ = retry.update(cx, |this, cx| {
                                        this.load_saved_views(window, cx);
                                    });
                                },
                            )
                            .self_start()
                            .mt(px(8.0))
                            .tab_index(0),
                        )
                    })
                    .child(
                        div()
                            .mt(px(18.0))
                            .text_size(px(13.0))
                            .font_medium()
                            .text_color(palette.text_primary)
                            .child("Save current filters"),
                    )
                    .child(
                        div()
                            .mt(px(3.0))
                            .mb(px(10.0))
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(current),
                    )
                    .child(self.render_save_row(palette, cx)),
            )
            .focus_trap("saved-views-focus", &self.menu_focus);
        let page = cx.weak_entity();
        let scrim = anchored().position(point(px(0.0), px(0.0))).child(
            div()
                .w(viewport.width)
                .h(viewport.height)
                .occlude()
                .bg(black().opacity(if palette.is_dark { 0.6 } else { 0.3 })),
        );
        div()
            .absolute()
            .inset_0()
            .child(deferred(scrim).with_priority(2))
            .child(render_anchored_popover(
                OpenMenu::SavedViews.popover_id(),
                div().absolute().left(px(left)).top(px(top)),
                card.into_any_element(),
                move |cx| {
                    page.update(cx, |this, cx| this.close_menu(cx))
                        .unwrap_or(false)
                },
                cx,
            ))
            .into_any_element()
    }

    fn render_save_row(&self, palette: SagePalette, cx: &Context<Self>) -> Div {
        let saved = &self.saved_views;
        let (view, cancel) = (cx.weak_entity(), cx.weak_entity());
        if let Some(taken) = &saved.replace {
            return h_flex()
                .min_h(px(36.0))
                .gap(px(9.0))
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(13.0))
                        .text_color(palette.text_primary)
                        .child(format!("Replace “{}” with these filters?", taken.name)),
                )
                .child(confirm_buttons(
                    "saved-views-replace",
                    "Replace view",
                    palette,
                    Some(&saved.keep_focus),
                    move |window, cx| {
                        let _ = cancel.update(cx, |this, cx| this.stop_asking(window, cx));
                    },
                    move |window, cx| {
                        let _ = view.update(cx, |this, cx| this.replace_saved_view(window, cx));
                    },
                ));
        }
        let name = saved.name.read(cx).value();
        let replaces = saved.views.iter().any(|view| view.name == name.trim());

        h_flex()
            .gap(px(9.0))
            .items_center()
            .child(
                div()
                    .debug_selector(|| "saved-views-name".to_owned())
                    .flex_1()
                    .min_w_0()
                    .h(px(36.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .rounded(px(9.0))
                    .bg(palette.input_bg)
                    .border_1()
                    .border_color(palette.hairline_strong)
                    .child(
                        Input::new(&self.saved_views.name)
                            .small()
                            .appearance(false)
                            .bordered(false),
                    ),
            )
            .child(
                action_button(
                    "saved-views-save",
                    if replaces {
                        "Replace view"
                    } else {
                        "Save view"
                    },
                    IconName::Plus,
                    name.trim().is_empty(),
                    palette,
                    move |_, window, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.save_current_view(window, cx);
                        });
                    },
                )
                .debug_selector(|| "saved-views-save".to_owned())
                .h(px(36.0))
                .tab_index(0)
                .focus_visible(move |style| style.border_color(palette.accent)),
            )
    }

    fn render_view_rows(&self, palette: SagePalette, cx: &Context<Self>) -> AnyElement {
        let saved = &self.saved_views;
        if saved.views.is_empty() {
            let text = if saved.loaded {
                "No saved views yet. Set your filters and give them a name."
            } else {
                ""
            };
            return div()
                .px(px(6.0))
                .py(px(12.0))
                .text_size(px(13.0))
                .text_color(palette.text_secondary)
                .child(text)
                .into_any_element();
        }
        let rows = saved.views.iter().map(|view| {
            let filters = self.describe_filters(view);
            let icon = if Grouping::from_label(&view.layout).is_some() {
                AssetIcon::Columns2
            } else {
                AssetIcon::ListTree
            };
            let row = h_flex()
                .h(px(62.0))
                .flex_shrink_0()
                .px(px(6.0))
                .gap(px(13.0))
                .items_center()
                .border_1()
                .border_color(transparent_black())
                .child(
                    Icon::new(icon)
                        .size(px(15.0))
                        .flex_shrink_0()
                        .text_color(palette.text_muted),
                );
            if let Some(rename) = saved.rename.as_ref().filter(|r| r.view == view.name) {
                return row
                    .child(render_new_name(rename, palette))
                    .into_any_element();
            }
            let selector = format!("saved-view-{}", view.name);
            let [show, rename, delete] = [(); 3].map(|()| view.name.clone());
            row.id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .role(Role::Button)
                .aria_label(view.name.clone())
                .tab_index(0)
                .cursor_pointer()
                .hover(move |style| style.bg(palette.row_hover).rounded(px(8.0)))
                .focus_visible(move |style| style.border_color(palette.accent).rounded(px(8.0)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.show_saved_view(&show, window, cx);
                }))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(13.5))
                                .line_height(px(20.0))
                                .font_medium()
                                .text_color(palette.text_primary)
                                .child(view.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(filters),
                        ),
                )
                .child(
                    dialog_icon_button(
                        format!("saved-view-rename-{}", view.name),
                        AssetIcon::Pencil,
                        "Rename this view",
                        palette,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.rename_saved_view(rename.clone(), window, cx);
                    })),
                )
                .child(
                    dialog_icon_button(
                        format!("saved-view-delete-{}", view.name),
                        IconName::Close,
                        "Delete this view",
                        palette,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.delete_saved_view(delete.clone(), window, cx);
                    })),
                )
                .into_any_element()
        });
        v_flex()
            .id("saved-views-rows")
            .max_h(px(VIEWS_PX))
            .overflow_y_scrollbar()
            .children(rows)
            .into_any_element()
    }
}

fn render_new_name(rename: &Rename, palette: SagePalette) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(px(2.0))
        .child(
            div()
                .debug_selector(|| "saved-view-new-name".to_owned())
                .child(Input::new(&rename.name).small()),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child("Enter to save"),
        )
}

fn dialog_icon_button(
    id: String,
    icon: impl IconNamed,
    label: &'static str,
    palette: SagePalette,
) -> Stateful<Div> {
    let selector = id.clone();
    icon_button(
        SharedString::from(id),
        Icon::new(icon)
            .size(px(13.0))
            .text_color(palette.text_muted),
        label,
    )
    .debug_selector(move || selector.clone())
    .tab_index(0)
    .border_1()
    .border_color(transparent_black())
    .hover(move |style| style.bg(palette.fill_soft))
    .focus_visible(move |style| style.border_color(palette.accent))
}
