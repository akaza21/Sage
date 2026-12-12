//! Context window (`% left`) usage model and `300px` breakdown popover.

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px, relative,
};
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::ComposerView;
use super::popovers::popover_shell;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) fn render_effort_section(
    effort_levels: &[String],
    selected_effort: Option<&str>,
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
) -> impl IntoElement {
    let mut pills = h_flex().gap(px(3.0)).flex_wrap();
    let def_st = state.clone();
    pills = pills.child(effort_pill(
        format!("eff-{slot_tag}-default"),
        "Default".to_owned(),
        selected_effort.is_none(),
        palette,
        move |_, _, cx| {
            def_st.update(cx, |s, cx| {
                s.selected_effort = None;
                cx.notify();
            });
        },
    ));
    for level in effort_levels {
        let on = selected_effort == Some(level.as_str());
        let st = state.clone();
        let lv = level.clone();
        let mut ch = level.chars();
        let label = ch
            .next()
            .map(|c| format!("{}{}", c.to_uppercase(), ch.as_str()))
            .unwrap_or_default();
        pills = pills.child(effort_pill(
            format!("eff-{slot_tag}-{level}"),
            label,
            on,
            palette,
            move |_, _, cx| {
                st.update(cx, |s, cx| {
                    s.selected_effort = Some(lv.clone());
                    cx.notify();
                });
            },
        ));
    }
    v_flex()
        .child(
            div()
                .h(px(1.0))
                .mx(px(6.0))
                .my(px(6.0))
                .bg(palette.hairline),
        )
        .child(
            v_flex()
                .px(px(8.0))
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.text_muted)
                        .child("Thinking effort"),
                )
                .child(pills),
        )
}

pub(super) fn render_model_footer(
    slot_tag: &str,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> impl IntoElement {
    let hover = palette.row_hover;
    let refresh_st = state.clone();
    let manage_st = state.clone();
    let manage_c = composer.clone();
    v_flex()
        .child(
            div()
                .h(px(1.0))
                .mx(px(6.0))
                .my(px(6.0))
                .bg(palette.hairline),
        )
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .px(px(4.0))
                .child(
                    h_flex()
                        .id(SharedString::from(format!("m-refresh-{slot_tag}")))
                        .h(px(26.0))
                        .px(px(8.0))
                        .gap(px(5.0))
                        .items_center()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .on_click(move |_, _, cx| {
                            refresh_st.update(cx, |s, cx| {
                                s.runtime.spawn_harness_discovery();
                                if let Some(hid) = s.selected_harness_id.clone() {
                                    s.request_harness_models_async(hid, cx);
                                }
                                s.push_toast("Refreshing harnesses…", false);
                                cx.notify();
                            });
                        })
                        .child(Icon::new(AssetIcon::RefreshCw).size(px(11.5)))
                        .child("Refresh harnesses"),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("m-manage-{slot_tag}")))
                        .h(px(26.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .on_click(move |_, _, cx| {
                            manage_c.update(cx, |c, cx| c.close_popover_silent(cx));
                            manage_st.update(cx, |s, cx| s.open_settings(cx));
                        })
                        .child("Manage harnesses…"),
                ),
        )
}

fn effort_pill(
    id: String,
    label: String,
    on: bool,
    palette: &SagePalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(id))
        .h(px(24.0))
        .px(px(9.0))
        .rounded_full()
        .flex()
        .items_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .bg(if on {
            palette.accent_surface
        } else {
            palette.fill_soft
        })
        .text_color(if on {
            palette.accent_text
        } else {
            palette.text_secondary
        })
        .on_click(on_click)
        .child(label)
}

pub(super) struct ContextUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub attached_tokens: u64,
    pub window_tokens: Option<u64>,
}

impl ContextUsage {
    pub(super) fn used(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.attached_tokens)
    }

    pub(super) fn pct(&self) -> Option<u32> {
        let cap = self.window_tokens.filter(|&w| w > 0)?;
        Some(((self.used().min(cap) * 100) / cap) as u32)
    }
}

pub(super) fn render_context_popover(usage: &ContextUsage, palette: &SagePalette) -> AnyElement {
    let used = usage.used();
    let mut rows = vec![
        ("Input tokens", usage.input_tokens, palette.accent),
        ("Output tokens", usage.output_tokens, palette.accent_text),
        (
            "Attachments & context",
            usage.attached_tokens,
            palette.text_secondary,
        ),
    ];
    if let Some(cap) = usage.window_tokens.filter(|&w| w > 0) {
        rows.push(("Free", cap.saturating_sub(used), palette.row_selected));
    }

    let left_label = usage
        .pct()
        .map(|pct| format!("{}% left", 100u32.saturating_sub(pct)))
        .unwrap_or_else(|| "Not reported".to_owned());
    let used_caption = match usage.window_tokens.filter(|&w| w > 0) {
        Some(cap) => format!("{} / {} tokens used", fmt_tokens(used), fmt_tokens(cap)),
        None => format!("{} tokens used", fmt_tokens(used)),
    };

    let mut pop = popover_shell(palette)
        .w(px(300.0))
        .p(px(12.0))
        .child(
            h_flex()
                .justify_between()
                .items_baseline()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("Context window"),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent_text)
                        .child(left_label),
                ),
        )
        .child(
            div()
                .pt(px(2.0))
                .text_size(px(11.5))
                .text_color(palette.text_muted)
                .child(used_caption),
        );

    if let Some(cap) = usage.window_tokens.filter(|&w| w > 0) {
        let mut bar = h_flex()
            .h(px(7.0))
            .rounded_full()
            .overflow_hidden()
            .bg(palette.row_selected)
            .my(px(8.0));
        for (_, count, color) in &rows[..3] {
            if *count > 0 {
                let frac = (*count).min(cap) as f32 / cap as f32;
                bar = bar.child(div().h_full().w(relative(frac)).bg(*color));
            }
        }
        pop = pop.child(bar);
    } else {
        pop = pop.child(div().h(px(6.0)));
    }

    for (label, count, color) in rows {
        pop = pop.child(
            h_flex()
                .h(px(22.0))
                .gap(px(8.0))
                .items_center()
                .child(div().size(px(8.0)).rounded(px(2.0)).bg(color))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(12.0))
                        .text_color(palette.text_body)
                        .child(label),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(fmt_tokens(count)),
                ),
        );
    }

    pop.into_any_element()
}

fn fmt_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", (tokens as f64) / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k", (tokens as f64) / 1_000.0)
    } else {
        tokens.to_string()
    }
}
