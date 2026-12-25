//! Cascading flyout cards (`More models`, `Older models`, `Effort`) for `model_menu.rs`.

use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Role, SharedString, StatefulInteractiveElement as _, Styled as _, Toggled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};

use super::model_menu::{MORE_ORDER, OLDER_ORDER};
use super::{ComposerView, ModelFlyout};
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::{KeyboardStop as _, MenuScroll};

pub(super) fn menu_row_hover(palette: &SagePalette) -> gpui::Hsla {
    if palette.is_dark {
        palette.fill_soft
    } else {
        palette.row_hover
    }
}

pub fn composer_bar_harnesses<'a>(
    harnesses: &'a [HarnessDefinition],
    disabled_harnesses: &[String],
    selected_harness_id: Option<&str>,
) -> Vec<&'a HarnessDefinition> {
    let mut ordered: Vec<&HarnessDefinition> = harnesses
        .iter()
        .filter(|h| {
            if disabled_harnesses.iter().any(|id| id == &h.id) {
                return false;
            }
            matches!(
                h.id.as_str(),
                "claude-code" | "codex" | "antigravity" | "pi"
            ) || h.install_state == "available"
                || selected_harness_id == Some(h.id.as_str())
        })
        .collect();
    ordered.sort_by_key(|h| match h.brand {
        Some(HarnessBrand::Claude) => 0,
        Some(HarnessBrand::Codex) => 1,
        Some(HarnessBrand::Antigravity) => 2,
        Some(HarnessBrand::Pi) => 3,
        Some(HarnessBrand::OpenCode) => 4,
        None => 5,
    });
    ordered
}

pub(super) struct HarnessBarProps<'a> {
    pub harnesses: &'a [HarnessDefinition],
    pub disabled_harnesses: &'a [String],
    pub selected_harness_id: Option<&'a str>,
    pub slot_tag: &'a str,
}

pub(super) fn render_harness_bar(
    props: &HarnessBarProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> gpui::Stateful<Div> {
    let HarnessBarProps {
        harnesses,
        disabled_harnesses,
        selected_harness_id,
        slot_tag,
    } = *props;
    let hover = menu_row_hover(palette);
    let ordered = composer_bar_harnesses(harnesses, disabled_harnesses, selected_harness_id);
    let scrollable = ordered.len() > 5;

    let mut bar = h_flex()
        .id(SharedString::from(format!("h-bar-{slot_tag}")))
        .w_full()
        .overflow_x_scroll()
        .px(px(6.0))
        .pt(px(6.0))
        .pb(px(6.0))
        .gap(px(2.0));
    for h in ordered {
        let is_sel = selected_harness_id == Some(h.id.as_str());
        let is_avail = h.install_state == "available";
        let short = match h.id.as_str() {
            "claude-code" => "Claude",
            "codex" => "Codex",
            "antigravity" => "Antigravity",
            "pi" => "Pi",
            "opencode" => "OpenCode",
            "oh-my-pi" => "Oh My Pi",
            "cursor-agent" => "Cursor",
            "gemini-cli" => "Gemini",
            _ => h.name.split_whitespace().next().unwrap_or(&h.name),
        };
        let (comp, hid) = (composer.clone(), h.id.clone());
        let _ = state;
        let dot = if is_avail {
            brand_color(h.brand, palette)
        } else {
            palette.text_dim
        };
        bar = bar.child(
            v_flex()
                .id(SharedString::from(format!("h-tab-{slot_tag}-{}", h.id)))
                .debug_selector(|| format!("h-tab-{slot_tag}-{}", h.id))
                .when(!scrollable, |d| d.flex_1().min_w(px(64.0)))
                .when(scrollable, |d| d.flex_shrink_0().min_w(px(68.0)))
                .h(px(46.0))
                .px(px(6.0))
                .gap(px(3.0))
                .items_center()
                .justify_center()
                .rounded(px(8.0))
                .cursor_pointer()
                .role(Role::Tab)
                .aria_label(h.name.clone())
                .aria_selected(is_sel)
                .keyboard_stop(palette)
                .when(is_sel, |d| d.bg(palette.row_selected))
                .when(!is_avail, |d| d.opacity(0.55))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    let target_hid = hid.clone();
                    comp.update(cx, |c, cx| {
                        c.preview_harness_tab(target_hid, cx);
                    });
                })
                .child(harness_mark_tinted(
                    &sage_ui_model::HarnessMark::from_harness(
                        h.brand,
                        &h.name,
                        h.binding_id.as_deref().or(Some(h.id.as_str())),
                    ),
                    15.0,
                    dot,
                    palette,
                ))
                .child(
                    div()
                        .whitespace_nowrap()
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
    if raw.eq_ignore_ascii_case("xhigh") {
        return "Extra".to_owned();
    }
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

pub(super) struct ModelRowProps<'a> {
    pub id: String,
    pub model: &'a ModelOption,
    pub selected: bool,
    pub close_flyout_on_hover: bool,
    pub order: isize,
    pub chat_key: &'a str,
}

pub(super) fn render_model_row(
    props: ModelRowProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let mid = props.model.id.clone();
    let ckey = props.chat_key.to_owned();
    let selected = props.selected;
    let close_flyout_on_hover = props.close_flyout_on_hover;
    let model = props.model;
    let st = state.clone();
    let comp = composer.clone();
    let hover_c = composer.clone();
    let dbg = props.id.clone();
    let check_dbg = format!("{dbg}-check");

    crate::popover::popover_menu_row_shell(SharedString::from(props.id), palette)
        .debug_selector(move || dbg.clone())
        .rounded(px(8.0))
        .menu_stop(model.name.clone(), palette)
        .role(Role::MenuItemRadio)
        .aria_toggled(Toggled::from(selected))
        .tab_index(props.order)
        .when(selected, |d| d.bg(palette.row_selected))
        .when(close_flyout_on_hover, |d| {
            d.on_hover(move |&entered, _, cx| {
                if entered {
                    hover_c.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::None, false, cx));
                }
            })
        })
        .on_click(move |_, win, cx| {
            let _ = &st;
            comp.update(cx, |c, cx| {
                c.commit_model_selection(&ckey, mid.clone(), win, cx);
            });
        })
        .child(
            Icon::new(AssetIcon::Sparkles)
                .size(px(14.0))
                .text_color(palette.text_muted),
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
        .when(selected, |row| {
            row.child(
                div().debug_selector(move || check_dbg.clone()).child(
                    Icon::new(IconName::Check)
                        .size(px(13.0))
                        .text_color(palette.text_muted),
                ),
            )
        })
}

pub(super) struct MoreModelsProps<'a> {
    pub more_models: &'a [&'a ModelOption],
    pub older_models: &'a [&'a ModelOption],
    pub selected_model_id: Option<&'a str>,
    pub older_open: bool,
    pub in_older: bool,
    pub chat_key: &'a str,
    pub slot_tag: &'a str,
}

pub(super) fn render_more_models_card(
    props: &MoreModelsProps<'_>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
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
                    ModelRowProps {
                        id: format!("m-more-{}-{j}", props.slot_tag),
                        model: m,
                        selected: props.selected_model_id == Some(m.id.as_str()),
                        close_flyout_on_hover: false,
                        order: MORE_ORDER,
                        chat_key: props.chat_key,
                    },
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
            crate::popover::popover_menu_row_shell(
                SharedString::from(format!("m-older-btn-{}", props.slot_tag)),
                palette,
            )
            .rounded(px(8.0))
            .menu_stop("Older models", palette)
            .aria_expanded(props.older_open)
            .tab_index(MORE_ORDER)
            .when(props.older_open, |d| d.bg(palette.row_selected))
            .on_hover(move |&entered, _, cx| {
                if entered {
                    hover_old.update(cx, |c, cx| c.set_model_flyout(ModelFlyout::Older, true, cx));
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
    chat_key: &str,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> Div {
    let mut inner = MenuScroll::new(format!("m-older-scroll-{slot_tag}"), px(210.0));
    for (j, m) in older_models.iter().enumerate() {
        inner = inner.child(render_model_row(
            ModelRowProps {
                id: format!("m-older-{slot_tag}-{j}"),
                model: m,
                selected: selected_model_id == Some(m.id.as_str()),
                close_flyout_on_hover: false,
                order: OLDER_ORDER,
                chat_key,
            },
            palette,
            state,
            composer,
        ));
    }
    card_shell(192.0, palette).child(inner)
}
