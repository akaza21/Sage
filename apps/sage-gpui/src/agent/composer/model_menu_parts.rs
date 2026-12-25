//! Empty-state readiness actions and effort/manage footer bars for the cascading model menu.

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessDefinition;

use super::model_menu::{EFFORT_ORDER, MANAGE_ORDER};
use super::{ComposerView, ModelFlyout};
use crate::popover::popover_menu_row_shell;
use crate::theme::SagePalette;
use crate::ui::{KeyboardStop as _, copy_and_toast, ghost_icon_button, picks};

pub(super) fn on_enter<V: 'static>(
    view: &Entity<V>,
    run: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let view = view.clone();
    move |entered, _, cx| {
        if *entered {
            view.update(cx, |view, cx| run(view, cx));
        }
    }
}

pub(super) fn menu_row_hover(palette: &SagePalette) -> gpui::Hsla {
    if palette.is_dark {
        palette.fill_soft
    } else {
        palette.row_hover
    }
}

pub(super) fn cap_effort(raw: &str) -> String {
    if raw.eq_ignore_ascii_case("xhigh") {
        return "Extra".to_owned();
    }
    let mut ch = raw.chars();
    ch.next()
        .map(|c| format!("{}{}", c.to_uppercase(), ch.as_str()))
        .unwrap_or_else(|| "Auto".to_owned())
}

pub(super) fn render_model_empty_state(
    selected_harness: Option<&HarnessDefinition>,
    models_loading: bool,
    slot_tag: &str,
    can_pick_for_chat: Option<&str>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let harness_full = selected_harness.map_or("Harness", |h| h.name.as_str());
    let hid_cur = selected_harness.map_or("", |h| h.id.as_str());
    let empty_state =
        crate::settings::ModelMenuEmptyState::classify(selected_harness, models_loading);
    let is_checking = empty_state == crate::settings::ModelMenuEmptyState::Checking;
    let message = div()
        .text_size(px(12.0))
        .whitespace_normal()
        .text_color(palette.text_muted)
        .child(empty_state.message(harness_full));

    let spinner = is_checking.then(|| {
        crate::loading::render_spinner(
            SharedString::from(format!("model-check-spinner-{slot_tag}")),
            crate::loading::SpinnerSize::Xs,
            palette.text_muted,
            true,
        )
    });
    let mut box_el = v_flex().child(
        h_flex()
            .px(px(8.0))
            .py(px(6.0))
            .gap(px(6.0))
            .items_center()
            .children(spinner)
            .child(message.min_w_0()),
    );
    let quiet = |id: &str, label: &'static str, color| {
        div()
            .id(SharedString::from(format!("{id}-{slot_tag}")))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(palette.fill_soft)
            .text_size(px(11.0))
            .text_color(color)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .menu_stop(label, palette)
            .child(label)
    };
    if empty_state == crate::settings::ModelMenuEmptyState::NotInstalled {
        let install = selected_harness.and_then(|h| h.install_command.clone());
        let install = install.map(|command| {
            quiet("m-copy-inst", "Copy install", palette.text_primary).on_click(picks(
                composer,
                move |c, _, cx| {
                    let copied = "Copied install command.";
                    copy_and_toast(&c.state, command.clone(), copied, cx);
                },
            ))
        });
        let (id, name) = (hid_cur.to_owned(), harness_full.to_owned());
        let locate = quiet("m-locate", "Locate binary…", palette.text_secondary)
            .on_click(picks(composer, move |c, window, cx| {
                c.locate_harness_binary(id.clone(), name.clone(), window, cx)
            }));
        box_el = box_el.child(
            h_flex()
                .px(px(8.0))
                .pb(px(4.0))
                .gap(px(6.0))
                .flex_wrap()
                .children(install)
                .child(locate),
        );
    } else if empty_state == crate::settings::ModelMenuEmptyState::NeedsSignIn {
        let id = hid_cur.to_owned();
        let button = empty_state_button(
            format!("m-signin-{slot_tag}"),
            "Sign in".to_owned(),
            palette,
        );
        box_el = box_el.child(button.on_click(picks(composer, move |c, _, cx| {
            c.close_popover_silent(cx);
            c.state
                .update(cx, |s, cx| s.start_harness_sign_in_async(id.clone(), cx));
        })));
    } else if empty_state == crate::settings::ModelMenuEmptyState::DefaultModel
        && let Some(chat_key) = can_pick_for_chat
    {
        let chat_key = chat_key.to_owned();
        let label = format!("Use {harness_full}");
        let button = empty_state_button(format!("m-use-{slot_tag}"), label, palette);
        box_el = box_el.child(button.on_click(picks(composer, move |c, window, cx| {
            c.commit_browsed_harness(&chat_key, cx);
            c.close_popover(window, cx);
        })));
    }
    box_el.into_any_element()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RowMark {
    NoSlot,
    None,
    Dot,
    Model,
}

impl RowMark {
    pub(super) const fn when(self, shown: bool) -> Self {
        if shown { self } else { Self::None }
    }
}

pub(super) fn model_menu_row(
    id: String,
    mark: RowMark,
    label: impl Into<SharedString>,
    color: Hsla,
    order: isize,
    palette: &SagePalette,
) -> Stateful<Div> {
    let label = label.into();
    let selector = id.clone();
    let slot = h_flex().w(px(14.0)).justify_center().flex_shrink_0();
    let slot = match mark {
        RowMark::NoSlot => None,
        RowMark::None => Some(slot),
        RowMark::Dot => Some(slot.child(div().size(px(5.0)).rounded_full().bg(palette.accent))),
        RowMark::Model => {
            let icon = Icon::new(AssetIcon::Sparkles).size(px(14.0));
            Some(slot.child(icon.text_color(palette.text_muted)))
        }
    };
    popover_menu_row_shell(SharedString::from(id), palette)
        .debug_selector(move || selector.clone())
        .rounded(px(8.0))
        .menu_stop(label.clone(), palette)
        .tab_index(order)
        .children(slot)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .text_color(color)
                .child(label),
        )
}

pub(super) fn chosen_row(
    row: Stateful<Div>,
    check_selector: String,
    palette: &SagePalette,
) -> Stateful<Div> {
    let check = Icon::new(IconName::Check).size(px(13.0));
    row.bg(palette.row_selected)
        .font_weight(FontWeight::MEDIUM)
        .child(
            div()
                .debug_selector(move || check_selector.clone())
                .child(check.text_color(palette.text_muted)),
        )
}

pub(super) fn opens_more(palette: &SagePalette) -> Icon {
    Icon::new(IconName::ChevronRight)
        .size(px(12.0))
        .text_color(palette.text_dim)
}

fn empty_state_button(id: String, label: String, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.accent_hover;
    div()
        .id(SharedString::from(id))
        .mx(px(8.0))
        .mb(px(4.0))
        .self_start()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(palette.accent)
        .text_size(px(11.5))
        .text_color(palette.text_inverse)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .menu_stop(label.clone(), palette)
        .child(label)
}

pub(super) fn render_effort_bar(
    supports_effort: bool,
    hover_opens: bool,
    effort_open: bool,
    effort_label: String,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    div()
        .p(px(6.0))
        .border_t_1()
        .border_color(palette.hairline)
        .child(
            model_menu_row(
                format!("m-effort-row-{slot_tag}"),
                RowMark::None,
                "Effort",
                if supports_effort {
                    palette.text_primary
                } else {
                    palette.text_dim
                },
                EFFORT_ORDER,
                palette,
            )
            .aria_label(format!("Effort: {effort_label}"))
            .aria_expanded(effort_open)
            .tab_stop(supports_effort)
            .when(effort_open, |d| d.bg(palette.row_selected))
            .when(!supports_effort, |d| d.cursor_default())
            .when(supports_effort && hover_opens, |d| {
                d.on_hover(on_enter(composer, |c, cx| {
                    c.set_model_flyout(ModelFlyout::Effort, true, cx);
                }))
            })
            .when(supports_effort, |d| {
                d.on_click(picks(composer, |c, _, cx| {
                    let next = if !c.flyout_from_hover && c.model_flyout == ModelFlyout::Effort {
                        ModelFlyout::None
                    } else {
                        ModelFlyout::Effort
                    };
                    c.set_model_flyout(next, false, cx);
                }))
            })
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(effort_label),
            )
            .when(supports_effort, |d| d.child(opens_more(palette))),
        )
        .into_any_element()
}

pub(super) fn render_manage_bar(
    hid_cur: &str,
    close_flyout_on_hover: bool,
    slot_tag: &str,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let harness_id = hid_cur.to_owned();
    h_flex()
        .id(SharedString::from(format!("m-manage-bar-{slot_tag}")))
        .p(px(6.0))
        .gap(px(4.0))
        .items_center()
        .border_t_1()
        .border_color(palette.hairline)
        .when(close_flyout_on_hover, |bar| {
            bar.on_hover(on_enter(composer, |c, cx| {
                c.set_model_flyout(ModelFlyout::None, false, cx);
            }))
        })
        .child(
            h_flex()
                .id(SharedString::from(format!("m-manage-{slot_tag}")))
                .flex_1()
                .h(px(28.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(7.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .menu_stop("Manage harnesses", palette)
                .tab_index(MANAGE_ORDER)
                .on_click(picks(composer, ComposerView::manage_harnesses))
                .child(div().w(px(14.0)).flex_shrink_0())
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child("Manage harnesses…"),
                ),
        )
        .child(
            ghost_icon_button(
                format!("m-refresh-{slot_tag}"),
                AssetIcon::RefreshCw,
                "Refresh harnesses",
            )
            .tab_index(MANAGE_ORDER)
            .on_click(picks(composer, move |c, _, cx| {
                c.state.update(cx, |s, cx| {
                    s.start_harness_refresh_with_toast("Refreshing harnesses…", cx);
                    if !harness_id.is_empty() {
                        s.request_harness_models_async(harness_id.clone(), cx);
                    }
                });
            })),
        )
        .into_any_element()
}
