//! Clean Chrome/ChatGPT-style browser navigation error page (`FF5`, `FF3`) and floating IME pill.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement, Styled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, StyledExt as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use url::Url;

use crate::theme::SagePalette;

use super::BrowserPane;

/// Typed Chromium launch error so missing-binary errors never depend on substring matching (`P3-18`).
pub(super) enum LaunchError {
    NoBrowserEngine,
    Failed(String),
}

impl LaunchError {
    pub(super) fn into_message(self) -> String {
        match self {
            Self::NoBrowserEngine => {
                "No Chromium, Chrome, or Edge binary found on this machine.".to_owned()
            }
            Self::Failed(msg) => msg,
        }
    }
}

/// Structured browser navigation error rendered as a native browser error page (`FF5`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserNavError {
    pub url: String,
    pub host: String,
    pub heading: String,
    pub detail: String,
    pub suggestions: Vec<&'static str>,
    pub code: String,
}

impl BrowserNavError {
    /// Typed browser-engine-missing error page (`P3-18`; never inferred by substring matching).
    pub fn no_browser_engine(url: &str) -> Self {
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| url.trim().to_owned());
        Self {
            url: url.to_owned(),
            host,
            heading: "Browser engine not found".to_owned(),
            detail: "Sage couldn't find Chromium, Chrome, or Edge on this machine.".to_owned(),
            suggestions: vec![
                "Install Microsoft Edge, Google Chrome, or Chromium",
                "Use Open externally to view this page in your default browser",
            ],
            code: "ERR_NO_BROWSER_ENGINE".to_owned(),
        }
    }

    /// Classifies a CDP/Chromium navigation failure into a plain-language browser error page
    /// matching Chrome/ChatGPT (`07-error-dns.png`). Never exposes raw `"CDP ..."` jargon (`FF3`).
    pub fn classify(url: &str, raw_error: &str) -> Self {
        let host = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .filter(|h| !h.is_empty())
            .unwrap_or_else(|| url.trim().to_owned());
        let label = if host.is_empty() {
            "This site".to_owned()
        } else {
            host.clone()
        };
        let code = extract_net_error_code(raw_error);
        match code.as_str() {
            "ERR_NAME_NOT_RESOLVED" => Self {
                url: url.to_owned(),
                host,
                heading: "This site can't be reached".to_owned(),
                detail: format!("{label}'s server IP address could not be found."),
                suggestions: vec![
                    "Checking the address for a typo",
                    "Checking your internet connection",
                ],
                code,
            },
            "ERR_CONNECTION_REFUSED" => Self {
                url: url.to_owned(),
                host,
                heading: "This site can't be reached".to_owned(),
                detail: format!("{label} refused to connect."),
                suggestions: vec![
                    "Checking that the server is running",
                    "Checking the host and port number",
                ],
                code,
            },
            "ERR_TIMED_OUT" | "ERR_CONNECTION_TIMED_OUT" => Self {
                url: url.to_owned(),
                host,
                heading: "This site can't be reached".to_owned(),
                detail: format!("{label} took too long to respond."),
                suggestions: vec![
                    "Checking your internet connection",
                    "Reloading the page in a moment",
                ],
                code,
            },
            c if c.starts_with("ERR_CERT_") || c.starts_with("ERR_SSL_") => Self {
                url: url.to_owned(),
                host,
                heading: "Your connection is not private".to_owned(),
                detail: format!("Sage couldn't verify the security certificate for {label}."),
                suggestions: vec![
                    "Checking that the site address is correct",
                    "Checking your system date and time",
                ],
                code,
            },
            "ERR_INVALID_URL" => Self {
                url: url.to_owned(),
                host,
                heading: "This site can't be reached".to_owned(),
                detail: raw_error.trim().to_owned(),
                suggestions: vec!["Checking the address for a typo"],
                code,
            },
            _ => Self {
                url: url.to_owned(),
                host,
                heading: "This site can't be reached".to_owned(),
                detail: format!("{label} could not be loaded right now."),
                suggestions: vec![
                    "Checking the address for a typo",
                    "Checking your internet connection",
                ],
                code,
            },
        }
    }
}

fn extract_net_error_code(raw: &str) -> String {
    if let Some(idx) = raw.find("ERR_") {
        let code: String = raw[idx..]
            .chars()
            .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_')
            .collect();
        if code.len() > 4 {
            return code;
        }
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("timeout") || lower.contains("timed out") {
        "ERR_TIMED_OUT".to_owned()
    } else if lower.contains("refused") {
        "ERR_CONNECTION_REFUSED".to_owned()
    } else if lower.contains("dns") || lower.contains("not resolved") {
        "ERR_NAME_NOT_RESOLVED".to_owned()
    } else if lower.contains("cert") || lower.contains("ssl") || lower.contains("tls") {
        "ERR_SSL_PROTOCOL_ERROR".to_owned()
    } else if lower.contains("invalid url") || lower.contains("unsupported scheme") {
        "ERR_INVALID_URL".to_owned()
    } else {
        "ERR_FAILED".to_owned()
    }
}

/// Sanitizes internal browser/CDP transport errors before showing any toast (`FF3`).
pub fn sanitize_browser_toast_error(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("pipe timeout") || lower.contains("timed out") {
        "The browser took too long to respond. Try reloading the page.".to_owned()
    } else if lower.contains("pipe closed") || lower.starts_with("cdp ") {
        "The browser session restarted. Reload to continue.".to_owned()
    } else {
        raw.to_owned()
    }
}

/// Renders the floating IME composition pill anchored near the active caret or last click (`P3-17`).
pub(super) fn render_ime_composition_pill(
    marked: String,
    anchor_pos: Option<gpui::Point<gpui::Pixels>>,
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
    match (anchor_pos, frame_bounds) {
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

/// Renders a clean Chrome/ChatGPT-style navigation error page (`FF5`, ref `07-error-dns.png`).
pub(super) fn render_browser_error_page(
    err: &BrowserNavError,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let reload_url = err.url.clone();
    v_flex()
        .id("browser-error-page")
        .debug_selector(|| "browser-error-page".into())
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(32.0))
        .child(
            v_flex()
                .w_full()
                .max_w(px(460.0))
                .gap(px(12.0))
                .child(
                    Icon::new(IconName::Globe)
                        .size(px(28.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div()
                        .text_size(px(18.0))
                        .font_semibold()
                        .text_color(p.text_primary)
                        .child(err.heading.clone()),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(p.text_secondary)
                        .whitespace_normal()
                        .child(err.detail.clone()),
                )
                .when(!err.suggestions.is_empty(), |col| {
                    col.child(
                        v_flex()
                            .gap(px(4.0))
                            .pt(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(p.text_muted)
                                    .child("Try:"),
                            )
                            .children(err.suggestions.iter().map(|tip| {
                                div()
                                    .pl(px(12.0))
                                    .text_size(px(12.0))
                                    .text_color(p.text_secondary)
                                    .child(format!("• {tip}"))
                            })),
                    )
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_dim)
                        .child(err.code.clone()),
                )
                .when(!reload_url.is_empty(), |col| {
                    col.child(
                        h_flex().pt(px(6.0)).child(
                            Button::new("browser-error-reload")
                                .debug_selector(|| "browser-error-reload".into())
                                .label("Reload")
                                .small()
                                .secondary()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.load_url(reload_url.clone(), window, cx);
                                })),
                        ),
                    )
                }),
        )
        .into_any_element()
}
