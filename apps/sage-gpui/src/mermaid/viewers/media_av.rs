//! Zero-idle-RAM Audio and Video artifact cards with waveform/poster visuals and safe URL validation.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use gpui::{
    AnyElement, Entity, FontWeight, IntoElement, ParentElement as _, SharedString, Styled as _,
    div, prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use url::Url;

use super::super::card::copy_toast;
use crate::editor::image_tab::format_byte_size;
use crate::state::WorkbenchState;
use crate::theme::{MONO_FONT_FAMILY, SagePalette};

/// Formats duration in seconds as `MM:SS` or `HH:MM:SS`.
pub fn format_media_duration(secs: f32) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".to_owned();
    }
    let total = secs.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Validates an external media playback URL, admitting only `http` and `https`.
pub fn validate_safe_media_url(raw: &str) -> Result<String, String> {
    let parsed = Url::parse(raw.trim()).map_err(|_| "Invalid media URL.".to_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Blocked non-HTTP(S) media URL.".to_owned());
    }
    Ok(parsed.to_string())
}

/// Renders a zero-idle-RAM Audio artifact card with waveform preview, metadata, and safe open control.
#[expect(
    clippy::too_many_arguments,
    reason = "public audio viewer entrypoint passes flat optional metadata fields"
)]
pub fn render_audio_viewer(
    id: impl Into<String>,
    title: &str,
    format: &str,
    duration_secs: Option<f32>,
    byte_len: Option<usize>,
    source_url: Option<&str>,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let id_str = id.into();
    let mut h = DefaultHasher::new();
    title.hash(&mut h);
    let seed = h.finish();
    let mut bars = h_flex().gap(px(3.0)).items_center().h(px(34.0));
    for i in 0..32u64 {
        let v = ((seed.wrapping_mul(31).wrapping_add(i * 17)) ^ (i * 13)) % 24;
        bars = bars.child(div().w(px(3.0)).h(px(8.0 + v as f32)).rounded(px(2.0)).bg(
            if i % 3 == 0 {
                p.accent
            } else {
                p.hairline_strong
            },
        ));
    }
    render_media_card(
        &id_str,
        "Audio",
        title,
        format,
        duration_secs,
        None,
        byte_len,
        source_url,
        bars.into_any_element(),
        state,
        *p,
    )
}

/// Renders a zero-idle-RAM Video poster card with resolution/duration metadata and safe open control.
#[expect(
    clippy::too_many_arguments,
    reason = "public video viewer entrypoint passes flat optional metadata fields"
)]
pub fn render_video_viewer(
    id: impl Into<String>,
    title: &str,
    format: &str,
    duration_secs: Option<f32>,
    dimensions: Option<(u32, u32)>,
    byte_len: Option<usize>,
    source_url: Option<&str>,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    let id_str = id.into();
    let poster = v_flex()
        .w_full()
        .h(px(160.0))
        .rounded(px(8.0))
        .bg(p.window)
        .border_1()
        .border_color(p.hairline)
        .items_center()
        .justify_center()
        .gap(px(8.0))
        .child(
            div()
                .size(px(40.0))
                .rounded_full()
                .bg(p.row_selected)
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(AssetIcon::Images)
                        .size(px(18.0))
                        .text_color(p.accent_text),
                ),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(p.text_muted)
                .child("Zero idle video decoding · Open externally to play"),
        );
    render_media_card(
        &id_str,
        "Video",
        title,
        format,
        duration_secs,
        dimensions,
        byte_len,
        source_url,
        poster.into_any_element(),
        state,
        *p,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "shared audio/video card renderer takes flat optional metadata and visual element"
)]
fn render_media_card(
    id: &str,
    kind: &'static str,
    title: &str,
    format: &str,
    duration_secs: Option<f32>,
    dimensions: Option<(u32, u32)>,
    byte_len: Option<usize>,
    source_url: Option<&str>,
    visual: AnyElement,
    state: Entity<WorkbenchState>,
    p: SagePalette,
) -> AnyElement {
    let mut parts: Vec<String> = Vec::new();
    if let Some((w, h)) = dimensions {
        parts.push(format!("{w} × {h}"));
    }
    if let Some(d) = duration_secs {
        parts.push(format_media_duration(d));
    }
    if let Some(n) = byte_len.filter(|&n| n > 0) {
        parts.push(format_byte_size(n));
    }
    let meta = parts.join(" · ");
    let safe_url = source_url.and_then(|u| validate_safe_media_url(u).ok());
    let copy_ref = source_url.unwrap_or(title).to_owned();
    let (wb_open, wb_copy) = (state.clone(), state);

    v_flex()
        .w_full()
        .rounded(px(10.0))
        .bg(p.card)
        .border_1()
        .border_color(p.hairline)
        .p(px(12.0))
        .gap(px(10.0))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    h_flex()
                        .gap(px(6.0))
                        .items_center()
                        .min_w_0()
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(p.row_selected)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.accent_text)
                                .child(format.trim().to_ascii_uppercase()),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .truncate()
                                .child(title.to_owned()),
                        ),
                )
                .when(!meta.is_empty(), |r| {
                    r.child(
                        div()
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .flex_shrink_0()
                            .child(meta),
                    )
                }),
        )
        .child(visual)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_dim)
                        .child(format!("{kind} artifact · Zero idle RAM")),
                )
                .child(
                    h_flex()
                        .gap(px(4.0))
                        .when_some(safe_url, |r, url| {
                            r.child(
                                Button::new(SharedString::from(format!("{id}-media-open")))
                                    .xsmall()
                                    .primary()
                                    .label("Play / Open")
                                    .on_click(move |_, _, cx| {
                                        cx.open_url(&url);
                                        wb_open.update(cx, |s, cx| {
                                            s.push_toast("Opened media in system player.", false);
                                            cx.notify();
                                        });
                                    }),
                            )
                        })
                        .child(
                            Button::new(SharedString::from(format!("{id}-media-copy")))
                                .xsmall()
                                .ghost()
                                .compact()
                                .icon(IconName::Copy)
                                .tooltip("Copy reference")
                                .on_click(move |_, _, cx| {
                                    copy_toast(
                                        copy_ref.clone(),
                                        "Copied media reference",
                                        wb_copy.clone(),
                                        cx,
                                    );
                                }),
                        ),
                ),
        )
        .into_any_element()
}
