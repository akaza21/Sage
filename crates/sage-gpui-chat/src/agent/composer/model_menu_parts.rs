//! Empty-state readiness actions and effort/manage footer bars for the cascading model menu.

use gpui::{
    AnyElement, App, Context, Div, Entity, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::HarnessDefinition;

use super::model_menu::{EFFORT_ORDER, MANAGE_ORDER};
use super::{ComposerView, ModelFlyout};
use sage_gpui_core::popover::popover_menu_row_shell;
use sage_gpui_core::settings_shared::harness_readiness::ModelMenuEmptyState;
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{
    KeyboardStop as _, Named as _, copy_and_toast, ghost_icon_button, picks, tinted_icon, words,
};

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

pub fn cap_effort(raw: &str) -> String {
    if raw.eq_ignore_ascii_case("xhigh") {
        return "Extra".to_owned();
    }
    let mut ch = raw.chars();
    let Some(first) = ch.next() else {
        return "Auto".to_owned();
    };
    first.to_uppercase().chain(ch).collect()
}

pub(super) fn render_model_empty_state(
    selected_harness: Option<&HarnessDefinition>,
    models_loading: bool,
    slot_tag: &str,
    can_pick_for_chat: Option<&str>,
    remote_host_name: Option<&str>,
    palette: &SagePalette,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    let hover = menu_row_hover(palette);
    let harness_full = selected_harness.map_or("Harness", |h| h.name.as_str());
    let hid_cur = selected_harness.map_or("", |h| h.id.as_str());
    let empty_state = ModelMenuEmptyState::classify(selected_harness, models_loading);
    let is_checking = empty_state == ModelMenuEmptyState::Checking;
    let text = if empty_state == ModelMenuEmptyState::NotInstalled
        && let Some(host_name) = remote_host_name
    {
        format!(
            "{harness_full} is not installed on {host_name}. Install it on that host, then click Refresh."
        )
    } else {
        empty_state.message(harness_full)
    };
    let line = if is_checking {
        let id = SharedString::from(format!("model-check-spinner-{slot_tag}"));
        sage_gpui_core::loading::loading_line(id, text, palette)
    } else {
        words(12.0, palette.text_muted, text)
    };
    let mut box_el = v_flex().child(line.px(px(8.0)).py(px(6.0)).whitespace_normal());
    let quiet = |id: &str, label: &'static str, color| {
        words(11.0, color, label)
            .named(format!("{id}-{slot_tag}"))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(palette.fill_soft)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .menu_stop(label, palette)
    };
    if empty_state == ModelMenuEmptyState::NotInstalled {
        let install_cmd = selected_harness.and_then(|h| h.install_command.clone());
        let (run_id, run_name) = (hid_cur.to_owned(), harness_full.to_owned());
        let run_install = install_cmd
            .clone()
            .filter(|_| remote_host_name.is_none() && !run_id.is_empty())
            .map(|command| {
                let hover_bg = palette.accent_hover;
                words(11.0, palette.text_inverse, "Install")
                    .named(format!("m-install-{slot_tag}"))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(palette.accent)
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover_bg))
                    .menu_stop("Install", palette)
                    .on_click(picks(composer, move |c, _, cx| {
                        c.close_popover_silent(cx);
                        c.state.update(cx, |s, cx| {
                            s.install_harness_in_terminal(
                                run_id.clone(),
                                run_name.clone(),
                                command.clone(),
                                cx,
                            );
                        });
                    }))
            });
        let copy_install = install_cmd.map(|command| {
            quiet("m-copy-inst", "Copy install", palette.text_primary).on_click(picks(
                composer,
                move |c, _, cx| {
                    let copied = "Copied install command.";
                    copy_and_toast(&c.state, command.clone(), copied, cx);
                },
            ))
        });
        let (id, name) = (hid_cur.to_owned(), harness_full.to_owned());
        let locate = remote_host_name.is_none().then(|| {
            quiet("m-locate", "Locate binary…", palette.text_secondary)
                .on_click(picks(composer, move |c, window, cx| {
                    c.locate_harness_binary(id.clone(), name.clone(), window, cx)
                }))
        });
        box_el = box_el.child(
            h_flex()
                .px(px(8.0))
                .pb(px(4.0))
                .gap(px(6.0))
                .flex_wrap()
                .children(run_install)
                .children(copy_install)
                .children(locate),
        );
    } else if empty_state == ModelMenuEmptyState::NeedsSignIn {
        let id = hid_cur.to_owned();
        let button = empty_state_button(
            format!("m-signin-{slot_tag}"),
            "Sign in".to_owned(),
            palette,
        );
        box_el = box_el.child(button.on_click(picks(composer, move |c, _, cx| {
            c.close_popover_silent(cx);
            c.state
                .update(cx, |s, cx| s.sign_in_to_harness(id.clone(), cx));
        })));
    } else if empty_state == ModelMenuEmptyState::DefaultModel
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
    let slot = h_flex().w(px(14.0)).justify_center().flex_shrink_0();
    let slot = match mark {
        RowMark::NoSlot => None,
        RowMark::None => Some(slot),
        RowMark::Dot => Some(slot.child(div().size(px(5.0)).rounded_full().bg(palette.accent))),
        RowMark::Model => {
            Some(slot.child(tinted_icon(AssetIcon::Sparkles, 14.0, palette.text_muted)))
        }
    };
    popover_menu_row_shell(SharedString::from(id.clone()), palette)
        .debug_selector(move || id.clone())
        .rounded(px(8.0))
        .menu_stop(label.clone(), palette)
        .tab_index(order)
        .children(slot)
        .child(words(12.5, color, label).flex_1().min_w_0().truncate())
}

pub(super) fn chosen_row(
    row: Stateful<Div>,
    check_selector: String,
    palette: &SagePalette,
) -> Stateful<Div> {
    let check = tinted_icon(IconName::Check, 13.0, palette.accent);
    row.bg(palette.row_selected)
        .font_medium()
        .child(div().named(check_selector).child(check))
}

pub(super) fn opens_more(palette: &SagePalette) -> Icon {
    tinted_icon(IconName::ChevronRight, 12.0, palette.text_dim)
}

fn empty_state_button(id: String, label: String, palette: &SagePalette) -> Stateful<Div> {
    let hover = palette.accent_hover;
    words(11.5, palette.text_inverse, label.clone())
        .named(id)
        .mx(px(8.0))
        .mb(px(4.0))
        .self_start()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(palette.accent)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .menu_stop(label, palette)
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
            .child(words(12.0, palette.text_muted, effort_label))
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
        .named(format!("m-manage-bar-{slot_tag}"))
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
                .named(format!("m-manage-{slot_tag}"))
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
                .child(words(12.0, palette.text_muted, "Manage harnesses…")),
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

pub(super) fn text_when(is_on: bool, palette: &SagePalette) -> Hsla {
    if is_on {
        palette.text_primary
    } else {
        palette.text_body
    }
}
