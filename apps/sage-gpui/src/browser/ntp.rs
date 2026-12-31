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
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use sage_browser::BrowsingHistory;
use sage_host_protocol::id::HostId;

use crate::loading::{
    DelayedLoadTracker, DelayedPhase, SpinnerSize, render_skeleton, render_spinner_unfocused,
};
use crate::theme::{SagePalette, ui_px};
use crate::ui::{tinted_icon, words};

use super::{
    BrowserPane,
    favicons::render_site_favicon,
    omnibox::format_display_url,
    omnibox_rules::{
        dev_server_empty_message, dev_server_section_title, logical_dev_server_url,
        remote_omnibox_badge_label,
    },
};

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
    let mut seen = HashSet::new();
    hl.recent
        .into_iter()
        .filter_map(|v| {
            let origin_url = super::omnibox_rules::origin_of_url(&v.url)?;
            seen.insert(origin_url.clone()).then(|| {
                let host = format_display_url(&origin_url, false);
                let label = v
                    .title
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| host.clone());
                RecentOriginEntry {
                    origin_url,
                    label,
                    host,
                }
            })
        })
        .take(MAX_NTP_RECENT_ORIGINS)
        .collect()
}

/// Disposable New Tab Page state owned by `BrowserPane` (`BP-3`).
pub(super) struct NtpState {
    pub(super) host_id: HostId,
    pub(super) host_label: Option<String>,
    pub(super) dev_ports: Vec<u16>,
    pub(super) dev_probe_loaded: bool,
    pub(super) dev_probe_delay: DelayedLoadTracker,
    pub(super) recent_origins: Vec<RecentOriginEntry>,
    pub(super) refresh_task: Option<Task<()>>,
    pub(super) recent_origins_task: Option<Task<()>>,
    pub(super) needs_autofocus: bool,
}

impl NtpState {
    pub(super) fn new(sandbox: bool) -> Self {
        let cached = super::fetch::cached_dev_servers_snapshot();
        Self {
            host_id: HostId::Local,
            host_label: None,
            dev_probe_loaded: sandbox || !cached.is_empty(),
            dev_ports: cached,
            dev_probe_delay: DelayedLoadTracker::default(),
            recent_origins: Vec::new(),
            refresh_task: None,
            recent_origins_task: None,
            needs_autofocus: !sandbox,
        }
    }
}

impl BrowserPane {
    pub(super) fn refresh_ntp_dev_servers(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let s = self.state.read(cx);
        let (active_host, runtime) = (s.active_host_id(), s.runtime.clone());
        let tab_iso = self
            .browser_tab_id
            .map(super::warm_start::get_tab_isolation);
        let host_id = tab_iso
            .as_ref()
            .filter(|i| i.host_id.is_remote())
            .map_or(active_host, |i| i.host_id);
        if self.ntp.host_id != host_id {
            self.ntp.host_id = host_id;
            self.ntp.host_label = None;
            self.ntp.dev_ports =
                super::fetch::cached_dev_servers_snapshot_for_host(host_id, &runtime);
            self.ntp.dev_probe_loaded = !self.ntp.dev_ports.is_empty();
            if !host_id.is_remote() {
                self.set_remote_proxy_session(None, None, cx);
            } else if let Some(tid) = self.browser_tab_id {
                let agent = tab_iso.as_ref().is_some_and(|i| i.agent_controlled);
                super::warm_start::set_tab_host_context(tid, host_id, agent);
            }
        }
        if force && self.ntp.dev_ports.is_empty() {
            self.ntp.dev_probe_loaded = false;
        }
        if !self.ntp.dev_probe_loaded {
            self.ntp
                .dev_probe_delay
                .start(cx, |pane| &mut pane.ntp.dev_probe_delay);
        }
        let history = runtime.browsing_history();
        let svg = cx.svg_renderer();
        self.ntp.recent_origins_task = Some(cx.spawn(async move |this, cx| {
            let bg = cx.background_executor();
            let recent = super::fetch::fetch_ntp_recent_origins(history, svg, bg).await;
            let _ = this.update(cx, |pane, cx| {
                super::favicons::flush_dropped_favicons(cx);
                pane.ntp.recent_origins = recent;
                cx.notify();
            });
        }));
        self.ntp.refresh_task = Some(cx.spawn(async move |this, cx| {
            let bg = cx.background_executor();
            let (ports, label, proxy_port) =
                super::fetch::fetch_ntp_dev_servers(host_id, &runtime, force, bg).await;
            let _ = this.update(cx, |pane, cx| {
                if pane.ntp.host_id == host_id {
                    pane.ntp.host_label = label;
                    if let (HostId::Remote(iid), Some(port)) = (host_id, proxy_port) {
                        pane.set_remote_proxy_session(Some(iid.to_string()), Some(port), cx);
                    }
                    pane.ntp.dev_ports = ports;
                    pane.ntp.dev_probe_loaded = true;
                    pane.ntp.dev_probe_delay.reset();
                    cx.notify();
                }
            });
        }));
    }
}

fn sel_div(id: &'static str) -> gpui::Stateful<gpui::Div> {
    div().id(id).debug_selector(move || id.into())
}

fn sel_row(id: &'static str) -> gpui::Stateful<gpui::Div> {
    h_flex().id(id).debug_selector(move || id.into())
}

pub(super) fn render_ntp(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let search_box = div()
        .relative()
        .w_full()
        .max_w(px(460.0))
        .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
            this.on_omnibox_nav_key_down(ev, window, cx);
        }))
        .child(
            sel_row("browser-ntp-search")
                .w_full()
                .h(px(38.0))
                .px(px(12.0))
                .gap(px(8.0))
                .rounded(px(10.0))
                .bg(p.composer)
                .border_1()
                .border_color(p.hairline_strong)
                .child(tinted_icon(IconName::Search, 14.0, p.text_muted))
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

    let mut recent = Vec::with_capacity(pane.ntp.recent_origins.len());
    for (i, e) in pane.ntp.recent_origins.iter().enumerate() {
        let id = format!("browser-ntp-recent-{i}");
        recent.push(ntp_link_row(id, &e.origin_url, &e.label, None, p, cx));
    }
    let mut pinned = Vec::with_capacity(pane.pinned_apps.len().min(8));
    for (i, a) in pane.pinned_apps.iter().take(8).enumerate() {
        let id = format!("browser-ntp-pin-{i}");
        let hint = format_display_url(&a.url, false);
        pinned.push(ntp_link_row(id, &a.url, &a.title, Some(hint), p, cx));
    }
    let dev_ports = &pane.ntp.dev_ports;
    let dev_body = if !pane.ntp.dev_probe_loaded && dev_ports.is_empty() {
        match pane.ntp.dev_probe_delay.phase() {
            DelayedPhase::Hidden => sel_div("browser-ntp-dev-pending")
                .h(px(26.0))
                .into_any_element(),
            DelayedPhase::Active | DelayedPhase::Slow => sel_row("browser-ntp-dev-skeleton")
                .gap(px(6.0))
                .children(
                    [("ntp-dev-sk-1", 96.0), ("ntp-dev-sk-2", 110.0)]
                        .into_iter()
                        .map(|(id, w)| {
                            render_skeleton(id, px(w), px(26.0), px(7.0), &p, pane.visible)
                        }),
                )
                .into_any_element(),
        }
    } else if dev_ports.is_empty() {
        sel_div("browser-ntp-dev-empty")
            .text_size(ui_px(12.0))
            .text_color(p.text_muted)
            .child(dev_server_empty_message(pane.ntp.host_id))
            .into_any_element()
    } else {
        let dev_buttons: Vec<_> = dev_ports
            .iter()
            .map(|&port| {
                let target = logical_dev_server_url(port);
                Button::new(SharedString::from(format!("browser-ntp-dev-{port}")))
                    .debug_selector(move || format!("browser-ntp-dev-{port}"))
                    .small()
                    .secondary()
                    .icon(IconName::Globe)
                    .label(format!("localhost:{port}"))
                    .on_click(
                        cx.listener(move |this, _, w, cx| this.load_url(target.clone(), w, cx)),
                    )
            })
            .collect();
        h_flex()
            .flex_wrap()
            .gap(px(6.0))
            .children(dev_buttons)
            .into_any_element()
    };
    let refresh = Button::new("browser-ntp-refresh-dev")
        .debug_selector(|| "browser-ntp-refresh-dev".into())
        .xsmall()
        .ghost()
        .icon(IconName::RefreshCw)
        .label("Refresh")
        .on_click(cx.listener(|this, _, _, cx| this.refresh_ntp_dev_servers(true, cx)))
        .into_any_element();
    let dev_section = ntp_section(
        "browser-ntp-dev-section",
        dev_server_section_title(pane.ntp.host_id, pane.ntp.host_label.as_deref()),
        remote_omnibox_badge_label(pane.ntp.host_id, pane.ntp.host_label.as_deref()),
        Some(refresh),
        p,
    )
    .child(dev_body);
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
        .when(!recent.is_empty(), |col| {
            col.child(
                ntp_section("browser-ntp-recent", "Recent", None, None, p)
                    .child(h_flex().flex_wrap().gap(px(6.0)).children(recent)),
            )
        })
        .when(!pinned.is_empty(), |col| {
            col.child(
                ntp_section("browser-ntp-pinned", "Pinned apps", None, None, p)
                    .child(v_flex().gap(px(3.0)).children(pinned)),
            )
        })
        .into_any_element()
}

fn ntp_section(
    id: &'static str,
    title: impl Into<SharedString>,
    badge: Option<String>,
    right: Option<AnyElement>,
    p: SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let label = div()
        .text_size(ui_px(11.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_muted)
        .child(title.into());
    v_flex()
        .id(id)
        .debug_selector(move || id.into())
        .w_full()
        .max_w(px(520.0))
        .gap(px(6.0))
        .child(
            h_flex()
                .justify_between()
                .child(h_flex().gap(px(8.0)).child(label).children(badge.map(|b| {
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(99.0))
                        .bg(p.accent_surface)
                        .text_size(ui_px(10.0))
                        .text_color(p.accent_text)
                        .child(b)
                })))
                .children(right),
        )
}

fn ntp_link_row(
    id: String,
    url: &str,
    label: &str,
    host_hint: Option<String>,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> gpui::Stateful<gpui::Div> {
    let (pill, target, dbg) = (host_hint.is_none(), url.to_owned(), id.clone());
    let (h, gap) = if pill { (30.0, 6.0) } else { (32.0, 8.0) };
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || dbg.clone())
        .h(px(h))
        .px(px(10.0))
        .gap(px(gap))
        .rounded(px(8.0))
        .cursor_pointer()
        .hover(|h| h.bg(p.row_hover))
        .when(pill, |d| {
            d.max_w(px(220.0))
                .bg(p.card)
                .border_1()
                .border_color(p.hairline)
        })
        .on_click(cx.listener(move |this, _, w, cx| this.load_url(target.clone(), w, cx)))
        .child(render_site_favicon(Some(url), 14.0, p.text_muted))
        .child(
            words(
                12.0,
                if pill { p.text_primary } else { p.text_body },
                label.to_owned(),
            )
            .flex_1()
            .min_w_0()
            .truncate(),
        )
        .when_some(host_hint, |d, hint| {
            d.child(words(11.0, p.text_muted, hint).max_w(px(160.0)).truncate())
        })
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
    if !loading {
        return render_site_favicon(url, 15.0, fg);
    }
    let sel = format!("browser-tab-spin-{tab_id}");
    h_flex()
        .id(SharedString::from(sel.clone()))
        .debug_selector(move || sel.clone())
        .size(px(16.0))
        .flex_shrink_0()
        .justify_center()
        .child(render_spinner_unfocused(
            SharedString::from(format!("browser-tab-ring-{tab_id}")),
            SpinnerSize::Md,
            p.text_primary,
            visible,
        ))
        .into_any_element()
}
