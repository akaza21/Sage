//! Collapsible page console drawer (`BP-9`): subscribes to CDP `Runtime.consoleAPICalled` and
//! `Log.entryAdded` ONLY while open, redacts & caps entries via `sage_browser::DiagnosticRings`,
//! and unsubscribes + suspends immediately on close (sleep rule).

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{ActiveTheme as _, Icon, IconName, StyledExt as _, h_flex, v_flex};
use sage_browser::{ConsoleEntry, DiagnosticRings};
use sage_core::limits::BROWSER_LIMITS;
use serde_json::{Value, json};

use crate::popover::filter_chip;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::chromium::{CdpError, ChromiumSession};
use super::worker::WorkerCommand;

const MAX_PENDING_CONSOLE_BATCH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConsoleFilter {
    #[default]
    All,
    Errors,
    Warnings,
}

impl ConsoleFilter {
    const ALL: [Self; 3] = [Self::All, Self::Errors, Self::Warnings];

    const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Errors => "errors",
            Self::Warnings => "warnings",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Errors => "Errors",
            Self::Warnings => "Warnings",
        }
    }

    fn matches(self, level: &str) -> bool {
        match self {
            Self::All => true,
            Self::Errors => matches!(level, "error" | "assert"),
            Self::Warnings => matches!(level, "warning" | "warn"),
        }
    }
}

/// Per-tab console state backed by `sage_browser::DiagnosticRings`.
pub struct ConsoleDrawerState {
    pub open: bool,
    pub filter: ConsoleFilter,
    rings: DiagnosticRings,
}

impl Default for ConsoleDrawerState {
    fn default() -> Self {
        let mut rings = DiagnosticRings::default();
        rings.suspend();
        Self {
            open: false,
            filter: ConsoleFilter::All,
            rings,
        }
    }
}

impl ConsoleDrawerState {
    pub fn set_open(&mut self, open: bool) {
        if self.open == open {
            return;
        }
        self.open = open;
        if open {
            self.rings = self.rings.resumed();
        } else {
            self.rings.suspend();
        }
    }

    pub fn push_event(&mut self, level: &str, text: &str) {
        self.rings.push_console(level, text);
    }

    pub fn clear(&mut self) {
        self.rings.clear_console();
    }

    pub fn is_suspended(&self) -> bool {
        self.rings.is_suspended()
    }

    pub fn entries(&self) -> Vec<ConsoleEntry> {
        self.rings
            .console(None, BROWSER_LIMITS.diagnostic_entries)
            .map(|(_, rows)| {
                rows.into_iter()
                    .filter(|e| self.filter.matches(&e.level))
                    .collect()
            })
            .unwrap_or_default()
    }
}

impl BrowserPane {
    pub fn toggle_console_drawer(&mut self, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        let next = !self.console.open;
        self.console.set_open(next);
        self.menu_open = false;
        if let Some(worker) = &self.worker {
            worker.submit_command(self.nav_seq, WorkerCommand::SetConsoleSubscribed(next));
        }
        cx.notify();
    }

    pub fn is_console_open(&self) -> bool {
        self.console.open
    }
}

pub(super) fn render_console_drawer(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let entries = pane.console.entries();
    let mut filters = h_flex().items_center().gap(px(4.0));
    for f in ConsoleFilter::ALL {
        filters = filters.child(filter_chip(
            SharedString::from(format!("browser-console-filter-{}", f.id())),
            f.label(),
            pane.console.filter == f,
            true,
            &p,
            cx.listener(move |this, _, _, cx| {
                this.console.filter = f;
                cx.notify();
            }),
        ));
    }

    let mut list = v_flex()
        .id("browser-console-list")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .px(px(8.0))
        .py(px(4.0))
        .gap(px(2.0));
    if entries.is_empty() {
        list = list.child(
            div()
                .py(px(8.0))
                .text_size(px(11.5))
                .text_color(p.text_muted)
                .child("No console output yet."),
        );
    } else {
        for entry in entries {
            let (badge_fg, row_bg) = match entry.level.as_str() {
                "error" | "assert" => (p.danger, p.danger_surface.opacity(0.35)),
                "warning" | "warn" => (p.warning, p.warning.opacity(0.10)),
                _ => (p.text_muted, gpui::transparent_black()),
            };
            list = list.child(
                h_flex()
                    .w_full()
                    .px(px(6.0))
                    .py(px(2.5))
                    .gap(px(8.0))
                    .rounded(px(4.0))
                    .bg(row_bg)
                    .items_start()
                    .child(
                        div()
                            .w(px(48.0))
                            .flex_shrink_0()
                            .font_family(mono.clone())
                            .text_size(px(10.5))
                            .text_color(badge_fg)
                            .child(entry.level),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono.clone())
                            .text_size(px(11.5))
                            .text_color(p.text_primary)
                            .child(entry.text),
                    ),
            );
        }
    }

    v_flex()
        .id("browser-console-drawer")
        .debug_selector(|| "browser-console-drawer".into())
        .h(px(176.0))
        .w_full()
        .flex_shrink_0()
        .bg(p.card)
        .border_t_1()
        .border_color(p.hairline_strong)
        .child(
            h_flex()
                .h(px(30.0))
                .w_full()
                .px(px(8.0))
                .gap(px(8.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(p.hairline)
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_medium()
                                .text_color(p.text_secondary)
                                .child("Console"),
                        )
                        .child(filters),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("browser-console-clear")
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .text_size(px(11.0))
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|h| h.bg(p.row_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.console.clear();
                                    cx.notify();
                                }))
                                .child("Clear"),
                        )
                        .child(
                            div()
                                .id("browser-console-close")
                                .size(px(22.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|h| h.bg(p.row_hover))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_console_drawer(cx);
                                }))
                                .child(
                                    Icon::new(IconName::Close)
                                        .size(px(12.0))
                                        .text_color(p.text_muted),
                                ),
                        ),
                ),
        )
        .child(list)
        .into_any_element()
}

pub(super) fn extract_cdp_console_event(msg: &Value) -> Option<(String, String)> {
    match msg["method"].as_str()? {
        "Runtime.consoleAPICalled" => {
            let level = msg
                .pointer("/params/type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_owned();
            let args = msg.pointer("/params/args").and_then(Value::as_array)?;
            let mut text = String::new();
            for arg in args.iter().take(16) {
                let piece = arg
                    .get("value")
                    .map(|v| match v {
                        Value::String(s) => s.clone(),
                        Value::Null => "null".to_owned(),
                        other => other.to_string(),
                    })
                    .or_else(|| {
                        arg.get("description")
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .or_else(|| arg.get("type").and_then(Value::as_str).map(str::to_owned));
                if let Some(p) = piece {
                    if !text.is_empty() {
                        text.push(' ');
                    }
                    text.push_str(&p);
                    if text.len() >= 2048 {
                        text.truncate(2048);
                        break;
                    }
                }
            }
            (!text.is_empty()).then_some((level, text))
        }
        "Log.entryAdded" => {
            let entry = msg.pointer("/params/entry")?;
            let level = entry["level"].as_str().unwrap_or("info").to_owned();
            let text = entry["text"].as_str().unwrap_or("").trim().to_owned();
            (!text.is_empty()).then_some((level, text))
        }
        _ => None,
    }
}

impl ChromiumSession {
    pub(super) fn set_console_subscribed(&mut self, enable: bool) -> Result<(), CdpError> {
        if self.sandbox.is_some() {
            return Ok(());
        }
        self.console_subscribed = enable;
        if enable {
            let _ = self.send_cdp("Runtime.enable", json!({}));
            let _ = self.send_cdp("Log.enable", json!({}));
        } else {
            self.pending_console.clear();
            let _ = self.send_cdp("Log.disable", json!({}));
            let _ = self.send_cdp("Runtime.disable", json!({}));
        }
        Ok(())
    }

    pub(super) fn record_console_event_if_subscribed(&mut self, msg: &Value) {
        if !self.console_subscribed || self.sandbox.is_some() {
            return;
        }
        if let Some(ev) = extract_cdp_console_event(msg) {
            if self.pending_console.len() >= MAX_PENDING_CONSOLE_BATCH {
                self.pending_console.remove(0);
            }
            self.pending_console.push(ev);
        }
    }

    pub(super) fn take_console_events(&mut self) -> Vec<(String, String)> {
        if self.pending_console.is_empty() {
            return Vec::new();
        }
        std::mem::take(&mut self.pending_console)
    }
}
