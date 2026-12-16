//! New-tab page inside an empty browser tab (`BP-3`):
//! centred `"Search or enter URL"` box, `"Running on this machine"` dev servers with Refresh,
//! `"Recent"` up to 8 distinct origins from `BrowsingHistory`, and `"Pinned apps"`.
//! Zero Chromium process starts until the user types or submits a query/URL.

use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Task, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};
use sage_browser::BrowsingHistory;
use url::Url;

use crate::loading::{
    DelayedLoadTracker, DelayedPhase, SpinnerSize, render_skeleton, render_spinner_unfocused,
};
use crate::theme::SagePalette;

use super::BrowserPane;
use super::favicons::{hydrate_favicons_from_history, render_site_favicon};
use super::omnibox::format_display_url;

pub const MAX_NTP_RECENT_ORIGINS: usize = 8;

/// One recent-origin tile shown on the Browser New Tab Page (`BP-3`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentOriginEntry {
    pub origin_url: String,
    pub label: String,
    pub host: String,
}

/// Loads up to 8 distinct recent origins from `BrowsingHistory` (runs off UI thread).
pub fn load_recent_origins(history: &BrowsingHistory) -> Vec<RecentOriginEntry> {
    let Ok(hl) = history.highlights(MAX_NTP_RECENT_ORIGINS as u32, 32) else {
        return Vec::new();
    };
    let mut seen_origins = HashSet::new();
    let mut out = Vec::with_capacity(MAX_NTP_RECENT_ORIGINS);
    for visit in hl.recent {
        let Ok(parsed) = Url::parse(&visit.url) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let origin_key = parsed.origin().ascii_serialization();
        if !seen_origins.insert(origin_key.clone()) {
            continue;
        }
        let host = format_display_url(&origin_key, false)
            .split('/')
            .next()
            .unwrap_or("")
            .to_owned();
        let label = visit
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| host.clone());
        out.push(RecentOriginEntry {
            origin_url: origin_key,
            label,
            host,
        });
        if out.len() >= MAX_NTP_RECENT_ORIGINS {
            break;
        }
    }
    out
}

/// Disposable New Tab Page state owned by `BrowserPane` (`BP-3`).
pub(super) struct NtpState {
    pub(super) dev_ports: Vec<u16>,
    pub(super) dev_probe_loaded: bool,
    pub(super) dev_probe_delay: DelayedLoadTracker,
    pub(super) recent_origins: Vec<RecentOriginEntry>,
    pub(super) refresh_task: Option<Task<()>>,
    pub(super) needs_autofocus: bool,
}

impl NtpState {
    pub(super) fn new(sandbox: bool) -> Self {
        let cached = super::fetch::cached_dev_servers_snapshot();
        Self {
            dev_probe_loaded: sandbox || !cached.is_empty(),
            dev_ports: cached,
            dev_probe_delay: DelayedLoadTracker::default(),
            recent_origins: Vec::new(),
            refresh_task: None,
            needs_autofocus: !sandbox,
        }
    }
}

impl BrowserPane {
    pub(super) fn refresh_ntp_dev_servers(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let history = self.state.read(cx).runtime.browsing_history();
        let svg = cx.svg_renderer();
        if force && self.ntp.dev_ports.is_empty() {
            self.ntp.dev_probe_loaded = false;
        }
        if !self.ntp.dev_probe_loaded {
            self.ntp
                .dev_probe_delay
                .start(cx, |pane| &mut pane.ntp.dev_probe_delay);
        }
        self.ntp.refresh_task = Some(cx.spawn(async move |this, cx| {
            let (ports, recent) = cx
                .background_executor()
                .spawn(async move {
                    hydrate_favicons_from_history(&history, &svg);
                    let ports = super::fetch::cached_local_dev_servers(
                        super::fetch::COMMON_DEV_PORTS,
                        force,
                    );
                    let recent = load_recent_origins(&history);
                    (ports, recent)
                })
                .await;
            let _ = this.update(cx, |pane, cx| {
                super::favicons::flush_dropped_favicons(cx);
                pane.ntp.dev_ports = ports;
                pane.ntp.dev_probe_loaded = true;
                pane.ntp.dev_probe_delay.reset();
                pane.ntp.recent_origins = recent;
                cx.notify();
            });
        }));
    }
}

pub(super) fn render_ntp(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let dev_ports = &pane.ntp.dev_ports;
    let recent = &pane.ntp.recent_origins;
    let pinned = &pane.pinned_apps;

    let search_box = div()
        .relative()
        .w_full()
        .max_w(px(460.0))
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
            this.on_url_bar_key_down(ev, window, cx);
        }))
        .child(
            h_flex()
                .id("browser-ntp-search")
                .debug_selector(|| "browser-ntp-search".into())
                .w_full()
                .h(px(38.0))
                .px(px(12.0))
                .gap(px(8.0))
                .items_center()
                .rounded(px(10.0))
                .bg(p.composer)
                .border_1()
                .border_color(p.hairline_strong)
                .child(
                    Icon::new(IconName::Search)
                        .size(px(14.0))
                        .text_color(p.text_muted),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&pane.ntp_input)
                            .small()
                            .appearance(false)
                            .bordered(false),
                    ),
                ),
        )
        .when(
            pane.omnibox.ntp_open && !pane.omnibox.suggestions.is_empty(),
            |wrap| wrap.child(super::omnibox::render_ntp_suggestions_overlay(pane, p, cx)),
        );

    let dev_section = v_flex()
        .id("browser-ntp-dev-section")
        .debug_selector(|| "browser-ntp-dev-section".into())
        .w_full()
        .max_w(px(520.0))
        .gap(px(6.0))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(section_heading("Running on this machine", p))
                .child(
                    Button::new("browser-ntp-refresh-dev")
                        .debug_selector(|| "browser-ntp-refresh-dev".into())
                        .xsmall()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .label("Refresh")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_ntp_dev_servers(true, cx);
                        })),
                ),
        )
        .child(if !pane.ntp.dev_probe_loaded && dev_ports.is_empty() {
            // EE7a (false empty state #3): wait 300 ms before showing skeletons; never show
            // "No local dev servers detected…" before the first probe finishes.
            match pane.ntp.dev_probe_delay.phase() {
                DelayedPhase::Hidden => div()
                    .id("browser-ntp-dev-pending")
                    .debug_selector(|| "browser-ntp-dev-pending".into())
                    .h(px(26.0))
                    .into_any_element(),
                DelayedPhase::Active | DelayedPhase::Slow => h_flex()
                    .id("browser-ntp-dev-skeleton")
                    .debug_selector(|| "browser-ntp-dev-skeleton".into())
                    .gap(px(6.0))
                    .child(render_skeleton(
                        "ntp-dev-sk-1",
                        px(96.0),
                        px(26.0),
                        px(7.0),
                        &p,
                        pane.visible,
                    ))
                    .child(render_skeleton(
                        "ntp-dev-sk-2",
                        px(110.0),
                        px(26.0),
                        px(7.0),
                        &p,
                        pane.visible,
                    ))
                    .into_any_element(),
            }
        } else if dev_ports.is_empty() {
            div()
                .id("browser-ntp-dev-empty")
                .debug_selector(|| "browser-ntp-dev-empty".into())
                .text_xs()
                .text_color(p.text_muted)
                .child("No local dev servers detected on common ports.")
                .into_any_element()
        } else {
            h_flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(dev_ports.iter().map(|&port| {
                    let target = format!("http://localhost:{port}");
                    Button::new(SharedString::from(format!("browser-ntp-dev-{port}")))
                        .debug_selector(move || format!("browser-ntp-dev-{port}"))
                        .small()
                        .secondary()
                        .icon(IconName::Globe)
                        .label(format!("localhost:{port}"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.load_url(target.clone(), window, cx);
                        }))
                }))
                .into_any_element()
        });

    let recent_section = (!recent.is_empty()).then(|| {
        v_flex()
            .id("browser-ntp-recent")
            .debug_selector(|| "browser-ntp-recent".into())
            .w_full()
            .max_w(px(520.0))
            .gap(px(6.0))
            .child(section_heading("Recent", p))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(recent.iter().enumerate().map(|(idx, entry)| {
                        let target = entry.origin_url.clone();
                        h_flex()
                            .id(SharedString::from(format!("browser-ntp-recent-{idx}")))
                            .debug_selector(move || format!("browser-ntp-recent-{idx}"))
                            .h(px(30.0))
                            .max_w(px(220.0))
                            .px(px(10.0))
                            .gap(px(6.0))
                            .items_center()
                            .rounded(px(8.0))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.hairline)
                            .cursor_pointer()
                            .hover(|h| h.bg(p.row_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.load_url(target.clone(), window, cx);
                            }))
                            .child(render_site_favicon(
                                Some(&entry.origin_url),
                                14.0,
                                p.text_muted,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(p.text_primary)
                                    .child(entry.label.clone()),
                            )
                    })),
            )
    });

    let pinned_section = (!pinned.is_empty()).then(|| {
        v_flex()
            .id("browser-ntp-pinned")
            .debug_selector(|| "browser-ntp-pinned".into())
            .w_full()
            .max_w(px(520.0))
            .gap(px(6.0))
            .child(section_heading("Pinned apps", p))
            .child(
                v_flex()
                    .gap(px(3.0))
                    .children(pinned.iter().take(8).enumerate().map(|(idx, app)| {
                        let target = app.url.clone();
                        h_flex()
                            .id(SharedString::from(format!("browser-ntp-pin-{idx}")))
                            .debug_selector(move || format!("browser-ntp-pin-{idx}"))
                            .h(px(32.0))
                            .px(px(10.0))
                            .gap(px(8.0))
                            .items_center()
                            .rounded(px(8.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(p.row_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.load_url(target.clone(), window, cx);
                            }))
                            .child(render_site_favicon(Some(&app.url), 14.0, p.text_muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(p.text_body)
                                    .child(app.title.clone()),
                            )
                            .child(
                                div()
                                    .max_w(px(160.0))
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(p.text_muted)
                                    .child(format_display_url(&app.url, false)),
                            )
                    })),
            )
    });

    v_flex()
        .id("browser-ntp")
        .debug_selector(|| "browser-ntp".into())
        .flex_1()
        .size_full()
        .p(px(24.0))
        .gap(px(20.0))
        .items_center()
        .justify_center()
        .child(search_box)
        .child(dev_section)
        .when_some(recent_section, |col, sec| col.child(sec))
        .when_some(pinned_section, |col, sec| col.child(sec))
        .into_any_element()
}

fn section_heading(title: &'static str, p: SagePalette) -> AnyElement {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(title)
        .into_any_element()
}

/// Renders a browser tab pill's leading icon: ChatGPT-style 16 px ring (full dim track +
/// rotating bright arc) while loading (`T4`/`KK11`), or real 15 px site favicon with globe fallback.
pub(crate) fn render_browser_tab_icon(
    tab_id: u64,
    loading: bool,
    visible: bool,
    url: Option<&str>,
    fg: gpui::Hsla,
    p: &SagePalette,
) -> AnyElement {
    if loading {
        let sel = format!("browser-tab-spin-{tab_id}");
        return div()
            .id(SharedString::from(sel.clone()))
            .debug_selector(move || sel.clone())
            .size(px(16.0))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(render_spinner_unfocused(
                SharedString::from(format!("browser-tab-ring-{tab_id}")),
                SpinnerSize::Md,
                p.text_primary,
                visible,
            ))
            .into_any_element();
    }
    render_site_favicon(url, 15.0, fg)
}
