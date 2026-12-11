//! Curated harness definition cards and brand dot palette mapping.

use gpui::{
    AnyElement, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{StyledExt as _, h_flex};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};

use super::ui::{meta_kv, status_badge, subcard};
use crate::theme::SagePalette;

pub(super) fn render_harness_card(
    harness: &HarnessDefinition,
    is_default: bool,
    palette: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    let dot_color = brand_dot_color(harness.brand, palette);
    let (badge_bg, badge_fg, badge_label) = match harness.install_state.as_str() {
        "available" => (palette.diff_add_bg, palette.success, "available"),
        "detecting" => (palette.row_selected, palette.warning, "detecting"),
        "unavailable" => (palette.danger_surface, palette.danger, "unavailable"),
        _ => (palette.row_selected, palette.text_muted, "not installed"),
    };
    let version_text = if harness.version_checking {
        Some("checking version...".to_owned())
    } else {
        harness.version.as_ref().map(|v| format!("v{v}"))
    };

    subcard(palette)
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .size(px(9.0))
                                .rounded_full()
                                .bg(dot_color)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_semibold()
                                .text_color(palette.text_primary)
                                .truncate()
                                .child(harness.name.clone()),
                        )
                        .when_some(version_text, |el, ver| {
                            el.child(
                                div()
                                    .text_xs()
                                    .font_family(mono.clone())
                                    .text_color(palette.text_muted)
                                    .child(ver),
                            )
                        }),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.0))
                        .flex_shrink_0()
                        .when(is_default, |el| {
                            el.child(status_badge(
                                "Default",
                                palette.accent_surface,
                                palette.accent_text,
                            ))
                        })
                        .child(status_badge(badge_label, badge_bg, badge_fg)),
                ),
        )
        .when(!harness.description.is_empty(), |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(palette.text_secondary)
                    .child(harness.description.clone()),
            )
        })
        .when_some(harness.resolved_path.clone(), |el, path| {
            el.child(meta_kv("Binary", path, palette, mono))
        })
        .when_some(harness.install_command.clone(), |el, cmd| {
            el.child(meta_kv("Install", cmd, palette, mono))
        })
        .into_any_element()
}

pub(super) fn brand_dot_color(brand: Option<HarnessBrand>, palette: SagePalette) -> Hsla {
    match brand {
        Some(HarnessBrand::Claude) => palette.brand_claude,
        Some(HarnessBrand::Codex) => palette.brand_codex,
        Some(HarnessBrand::Antigravity) => palette.brand_antigravity,
        Some(HarnessBrand::Pi) => palette.brand_pi,
        Some(HarnessBrand::OpenCode) => palette.accent,
        None => palette.text_muted,
    }
}
