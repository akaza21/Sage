//! Bounded HTTP fallback preview cards and "Open in System Browser" CTA for `BrowserPane`.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, SharedString, Styled,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};

use crate::theme::SagePalette;

use super::BrowserPane;
use super::fetch::{PreviewDocument, PreviewState};
use super::ntp::render_ntp;

/// Renders the floating IME composition pill anchored near the last click position (`BB24`/`P3-13`).
pub(super) fn render_ime_composition_pill(
    marked: String,
    last_click_pos: Option<gpui::Point<gpui::Pixels>>,
    frame_bounds: Option<gpui::Bounds<gpui::Pixels>>,
    p: SagePalette,
) -> AnyElement {
    let pill = div()
        .debug_selector(|| "browser-ime-composition".into())
        .absolute()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(6.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.accent)
        .text_xs()
        .text_color(p.text_primary)
        .child(marked);
    match (last_click_pos, frame_bounds) {
        (Some(pos), Some(bounds)) => {
            let max_x = (f32::from(bounds.size.width) - 120.0).max(8.0);
            let max_y = (f32::from(bounds.size.height) - 28.0).max(8.0);
            let rel_x = (f32::from(pos.x - bounds.origin.x)).clamp(8.0, max_x);
            let rel_y = (f32::from(pos.y - bounds.origin.y) + 18.0).clamp(8.0, max_y);
            pill.left(px(rel_x)).top(px(rel_y))
        }
        _ => pill.bottom(px(8.0)).left(px(8.0)),
    }
    .into_any_element()
}

pub(super) fn render_fallback(
    pane: &BrowserPane,
    state: &PreviewState,
    engine_note: Option<&str>,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let body = match state {
        PreviewState::Idle => render_ntp(pane, p, cx),
        PreviewState::Loaded(doc) => render_loaded_doc(doc, p, mono, cx),
        PreviewState::ExternalOnly { url, host, reason } => {
            render_external_only(url, host, reason, p, mono, cx)
        }
        PreviewState::Error { url, message } => render_error(url, message, p, cx),
    };
    v_flex()
        .w_full()
        .when_some(engine_note, |el, note| {
            el.child(
                h_flex()
                    .px_3()
                    .py(px(6.0))
                    .gap(px(6.0))
                    .items_center()
                    .bg(p.row_selected)
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(12.0))
                            .text_color(p.warning),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child(format!(
                                "Basic preview (browser engine unavailable: {note})"
                            )),
                    ),
            )
        })
        .child(body)
        .into_any_element()
}

fn render_loaded_doc(
    doc: &PreviewDocument,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let (badge_bg, badge_fg) = if (200..300).contains(&doc.status_code) {
        (p.diff_add_bg, p.success)
    } else if (300..400).contains(&doc.status_code) {
        (p.row_selected, p.warning)
    } else {
        (p.danger_surface, p.danger)
    };
    let open_url = doc.url.clone();
    v_flex()
        .p_4()
        .gap_3()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .truncate()
                        .child(doc.title.clone()),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .rounded_full()
                        .bg(badge_bg)
                        .text_xs()
                        .font_family(mono.clone())
                        .text_color(badge_fg)
                        .flex_shrink_0()
                        .child(format!("{} {}", doc.status_code, doc.status_text)),
                ),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(p.text_muted)
                .child(format!(
                    "{} · {} · {} B · {} ms",
                    doc.host, doc.content_type, doc.bytes_read, doc.elapsed_ms
                )),
        )
        .when_some(doc.redirect_location.clone(), |el, loc| {
            el.child(
                div()
                    .text_xs()
                    .text_color(p.warning)
                    .child(format!("Redirects to: {loc}")),
            )
        })
        .child(
            div()
                .p_3()
                .rounded_md()
                .bg(p.card)
                .border_1()
                .border_color(p.hairline)
                .text_xs()
                .font_family(mono.clone())
                .text_color(p.text_secondary)
                .child(doc.snippet.clone()),
        )
        .child(open_system_browser_btn("preview-loaded-open", open_url, cx))
        .into_any_element()
}

fn render_external_only(
    url: &str,
    host: &str,
    reason: &str,
    p: SagePalette,
    mono: &SharedString,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    v_flex()
        .p_4()
        .gap_3()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Globe).text_color(p.accent))
                .child(div().text_sm().font_semibold().child(host.to_owned())),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(p.text_muted)
                .child(url.to_owned()),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child(reason.to_owned()),
        )
        .child(open_system_browser_btn(
            "preview-open-https",
            url.to_owned(),
            cx,
        ))
        .into_any_element()
}

fn render_error(
    url: &str,
    message: &str,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let retry_url = url.to_owned();
    let ext_url = url.to_owned();
    v_flex()
        .p_4()
        .gap_3()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::CircleAlert).text_color(p.danger))
                .child(div().text_sm().font_semibold().child("Preview unavailable")),
        )
        .child(
            div()
                .text_xs()
                .text_color(p.text_secondary)
                .child(message.to_owned()),
        )
        .when(!url.is_empty(), |el| {
            el.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("preview-retry")
                            .label("Retry")
                            .icon(IconName::RefreshCw)
                            .small()
                            .secondary()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.load_url(retry_url.clone(), window, cx);
                            })),
                    )
                    .child(open_system_browser_btn("preview-error-open", ext_url, cx)),
            )
        })
        .into_any_element()
}

fn open_system_browser_btn(
    id: &'static str,
    url: String,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    h_flex()
        .gap_2()
        .child(
            Button::new(id)
                .label("Open in System Browser")
                .icon(IconName::ExternalLink)
                .small()
                .primary()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_external(url.clone(), cx);
                })),
        )
        .into_any_element()
}
