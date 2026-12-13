//! Cascading flyout cards (`More models`, `Older models`, `Effort`) for `model_menu.rs`.

use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
    px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Icon, IconName, h_flex, v_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};

use super::{ComposerView, ModelFlyout};
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_brand_icon};

pub(super) fn render_harness_bar(
    harnesses: &[HarnessDefinition],
    selected_harness_id: Option<&str>,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let hover = palette.row_hover;
    let mut ordered: Vec<&HarnessDefinition> = harnesses.iter().collect();
    ordered.sort_by_key(|h| match h.brand {
        Some(HarnessBrand::Claude) => 0,
        Some(HarnessBrand::Codex) => 1,
        Some(HarnessBrand::Antigravity) => 2,
        Some(HarnessBrand::Pi) => 3,
        Some(HarnessBrand::OpenCode) => 4,
        None => 5,
    });

    let mut visible: Vec<&HarnessDefinition> = ordered.iter().take(4).copied().collect();
    if let Some(sel_id) = selected_harness_id
        && !visible.iter().any(|h| h.id == sel_id)
        && let Some(sel_h) = ordered.iter().find(|h| h.id == sel_id).copied()
    {
        if visible.len() == 4 {
            visible[3] = sel_h;
        } else {
            visible.push(sel_h);
        }
    }

    let mut bar = h_flex().px(px(6.0)).pt(px(6.0)).pb(px(6.0)).gap(px(3.0));
    for h in visible {
        let is_sel = selected_harness_id == Some(h.id.as_str());
        let is_avail = h.install_state == "available";
        let short = match h.brand {
            Some(HarnessBrand::Claude) => "Claude",
            Some(HarnessBrand::Codex) => "Codex",
            Some(HarnessBrand::Antigravity) => "Antigravity",
            Some(HarnessBrand::Pi) => "Pi",
            _ => h.name.split_whitespace().next().unwrap_or(&h.name),
        };
        let (st, comp, hid) = (state.clone(), composer.clone(), h.id.clone());
        let dot = if is_avail {
            brand_color(h.brand, palette)
        } else {
            palette.text_dim
        };
        bar = bar.child(
            v_flex()
                .id(SharedString::from(format!("h-tab-{slot_tag}-{}", h.id)))
                .flex_1()
                .min_w_0()
                .h(px(46.0))
                .px(px(3.0))
                .gap(px(3.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(palette.row_selected))
                .when(!is_avail, |d| d.opacity(0.55))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    comp.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
                    st.update(cx, |s, cx| s.select_harness_optimistic(hid.clone(), cx));
                })
                .child(harness_brand_icon(h.brand, 15.0, dot))
                .child(
                    div()
                        .max_w_full()
                        .truncate()
                        .text_size(px(10.5))
                        .when(is_sel, |d| d.font_weight(FontWeight::MEDIUM))
                        .text_color(if is_sel {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        })
                        .child(short.to_owned()),
                ),
        );
    }
    bar
}

pub(super) fn cap_effort(raw: &str) -> String {
    let mut ch = raw.chars();
    ch.next()
        .map(|c| format!("{}{}", c.to_uppercase(), ch.as_str()))
        .unwrap_or_else(|| "Auto".to_owned())
}

fn fmt_window_hint(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

pub(super) fn card_shell(width: f32, palette: &SagePalette) -> Div {
    v_flex()
        .w(px(width))
        .p(px(6.0))
        .gap(px(1.0))
        .bg(palette.popover)
        .rounded(px(12.0))
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn render_model_row(
    id: String,
    model: &ModelOption,
    selected: bool,
    close_flyout_on_hover: bool,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let mid = model.id.clone();
    let st = state.clone();
    let comp = composer.clone();
    let hover_c = composer.clone();

    h_flex()
        .id(SharedString::from(id))
        .h(px(30.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when(close_flyout_on_hover, |d| {
            d.on_hover(move |&entered, _, cx| {
                if entered {
                    hover_c.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
                }
            })
        })
        .on_click(move |_, win, cx| {
            st.update(cx, |s, cx| s.select_model(mid.clone(), cx));
            comp.update(cx, |c, cx| c.close_popover(win, cx));
        })
        .child(
            h_flex()
                .w(px(14.0))
                .justify_center()
                .flex_shrink_0()
                .when(selected, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(palette.text_primary),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(12.5))
                .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                .text_color(if selected {
                    palette.text_primary
                } else {
                    palette.text_body
                })
                .child(model.name.clone()),
        )
        .when_some(model.context_window, |row, win| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(fmt_window_hint(win)),
            )
        })
}

pub(super) struct MoreModelsProps<'a> {
    pub more_models: &'a [&'a ModelOption],
    pub older_models: &'a [&'a ModelOption],
    pub selected_model_id: Option<&'a str>,
    pub older_open: bool,
    pub in_older: bool,
    pub slot_tag: &'a str,
}

pub(super) fn render_more_models_card(
    props: &MoreModelsProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let hover = palette.row_hover;
    let mut card = card_shell(196.0, palette);
    for (j, m) in props.more_models.iter().enumerate() {
        let back_c = composer.clone();
        card = card.child(
            div()
                .id(SharedString::from(format!(
                    "m-more-wrap-{}-{j}",
                    props.slot_tag
                )))
                .on_hover(move |&entered, _, cx| {
                    if entered {
                        back_c.update(cx, |c, cx| {
                            if c.model_flyout == ModelFlyout::Older {
                                c.set_model_flyout(ModelFlyout::More, true, cx);
                            }
                        });
                    }
                })
                .child(render_model_row(
                    format!("m-more-{}-{j}", props.slot_tag),
                    m,
                    props.selected_model_id == Some(m.id.as_str()),
                    false,
                    palette,
                    state,
                    composer,
                )),
        );
    }
    if !props.older_models.is_empty() {
        let hover_old = composer.clone();
        let click_old = composer.clone();
        card = card.child(
            h_flex()
                .id(SharedString::from(format!(
                    "m-older-btn-{}",
                    props.slot_tag
                )))
                .h(px(30.0))
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .when(props.older_open, |d| d.bg(palette.row_selected))
                .hover(move |s| s.bg(hover))
                .on_hover(move |&entered, _, cx| {
                    if entered {
                        hover_old
                            .update(cx, |c, cx| c.set_model_flyout(ModelFlyout::Older, true, cx));
                    }
                })
                .on_click(move |_, _, cx| {
                    click_old.update(cx, |c, cx| {
                        let next = if !c.flyout_from_hover && c.model_flyout == ModelFlyout::Older {
                            ModelFlyout::More
                        } else {
                            ModelFlyout::Older
                        };
                        c.set_model_flyout(next, false, cx);
                    });
                })
                .child(
                    h_flex()
                        .w(px(14.0))
                        .justify_center()
                        .flex_shrink_0()
                        .when(props.in_older, |d| {
                            d.child(div().size(px(5.0)).rounded_full().bg(palette.accent))
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.5))
                        .text_color(if props.older_open {
                            palette.text_primary
                        } else {
                            palette.text_body
                        })
                        .child("Older models"),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(12.0))
                        .text_color(palette.text_dim),
                ),
        );
    }
    card
}

pub(super) fn render_older_models_card(
    older_models: &[&ModelOption],
    selected_model_id: Option<&str>,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let mut inner = v_flex()
        .id(SharedString::from(format!("m-older-scroll-{slot_tag}")))
        .max_h(px(210.0))
        .gap(px(1.0))
        .overflow_y_scrollbar();
    for (j, m) in older_models.iter().enumerate() {
        inner = inner.child(render_model_row(
            format!("m-older-{slot_tag}-{j}"),
            m,
            selected_model_id == Some(m.id.as_str()),
            false,
            palette,
            state,
            composer,
        ));
    }
    card_shell(192.0, palette).child(inner)
}

pub(super) fn render_effort_card(
    effort_levels: &[String],
    selected_effort: Option<&str>,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let mut card = card_shell(148.0, palette);
    for opt in std::iter::once(None).chain(effort_levels.iter().map(Some)) {
        let on = selected_effort == opt.map(String::as_str);
        let id = match opt {
            Some(lv) => format!("m-eff-{slot_tag}-{lv}"),
            None => format!("m-eff-def-{slot_tag}"),
        };
        let label = opt.map_or_else(|| "Default".to_owned(), |lv| cap_effort(lv));
        let (st, comp, next_eff) = (state.clone(), composer.clone(), opt.cloned());
        card = card.child(effort_row(id, label, on, palette, move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.selected_effort = next_eff.clone();
                cx.notify();
            });
            comp.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
        }));
    }
    card
}

fn effort_row(
    id: String,
    label: String,
    selected: bool,
    palette: &SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let hover = palette.row_hover;
    h_flex()
        .id(SharedString::from(id))
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(on_click)
        .child(
            h_flex()
                .w(px(14.0))
                .justify_center()
                .flex_shrink_0()
                .when(selected, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(px(13.0))
                            .text_color(palette.text_primary),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(12.5))
                .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                .text_color(if selected {
                    palette.text_primary
                } else {
                    palette.text_body
                })
                .child(label),
        )
}
