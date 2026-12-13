//! Usage limit progress bar rows, credits footer, and stale-age line for `usage_popover.rs`.

use gpui::{
    AnyElement, FontWeight, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{h_flex, v_flex};

use crate::theme::SagePalette;

#[derive(Debug, Clone)]
pub(super) struct UsageRowView {
    pub label: String,
    pub remaining_pct: u8,
    pub reset_label: Option<String>,
}

pub(super) fn render_usage_bars(
    rows: &[UsageRowView],
    remaining_credits: Option<f64>,
    stale_age: Option<&str>,
    palette: SagePalette,
) -> AnyElement {
    let max_chars = rows
        .iter()
        .map(|r| r.label.chars().count())
        .max()
        .unwrap_or(0);
    let label_w = match max_chars {
        13.. => 128.0,
        8..=12 => 88.0,
        _ => 64.0,
    };
    let has_any_reset = rows.iter().any(|r| r.reset_label.is_some());
    let mut col = v_flex().w_full().gap(px(4.0));
    for row in rows {
        let low = row.remaining_pct <= 20;
        let bar_color = if low {
            palette.warning
        } else if palette.is_dark {
            palette.text_primary
        } else {
            palette.text_body
        };
        let fill_ratio = (f32::from(row.remaining_pct) / 100.0).clamp(0.0, 1.0);
        col = col.child(
            h_flex()
                .w_full()
                .h(px(22.0))
                .gap(px(10.0))
                .items_center()
                .child(
                    div()
                        .w(px(label_w))
                        .flex_shrink_0()
                        .truncate()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(row.label.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(68.0))
                        .h(px(4.0))
                        .rounded_full()
                        .bg(palette.hairline_strong)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(fill_ratio))
                                .rounded_full()
                                .bg(bar_color),
                        ),
                )
                .child(
                    h_flex()
                        .w(px(62.0))
                        .flex_shrink_0()
                        .justify_end()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if low {
                            palette.warning
                        } else {
                            palette.text_primary
                        })
                        .child(format!("{}% left", row.remaining_pct)),
                )
                .when(has_any_reset, |r| {
                    let has_reset = row.reset_label.is_some();
                    let label = row.reset_label.clone().unwrap_or_else(|| "—".to_owned());
                    r.child(
                        h_flex()
                            .w(px(54.0))
                            .flex_shrink_0()
                            .justify_end()
                            .whitespace_nowrap()
                            .text_size(px(11.0))
                            .text_color(if has_reset {
                                palette.text_dim
                            } else {
                                palette.text_disabled
                            })
                            .child(label),
                    )
                }),
        );
    }
    if let Some(credits) = remaining_credits {
        col = col.child(
            h_flex()
                .pt(px(2.0))
                .border_t_1()
                .border_color(palette.hairline)
                .justify_between()
                .text_size(px(11.0))
                .child(div().text_color(palette.text_muted).child("Credits"))
                .child(
                    div()
                        .text_color(palette.text_secondary)
                        .child(format!("{credits:.0} left")),
                ),
        );
    }
    if let Some(age) = stale_age {
        col = col.child(
            div()
                .pt(px(1.0))
                .text_size(px(10.5))
                .text_color(palette.text_dim)
                .child(age.to_owned()),
        );
    }
    col.into_any_element()
}
