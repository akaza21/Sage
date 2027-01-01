//! Dynamic top tab strip for Agent Mode right pane (`R01`, `R12`).
//!
//! Renders only open resource tabs (no hardcoded always-present `Changes`/`Preview`/`Artifacts`
//! pills), hover-only close buttons on inactive tabs, `+` launcher toggle, conditional
//! `Follow latest` button (only when >1 tab or split chats), and maximize/restore.

use std::time::Duration;

use gpui::{
    App, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, ScrollEvent,
    ScrollHandle, Stateful, StatefulInteractiveElement, Styled, div, point, prelude::*, px,
};
use gpui_component::button::Button;
use gpui_component::{Icon, IconName, h_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::HarnessMark;
use sage_workbench_store::PinnedAppRecord;

use super::AgentRightPane;
use super::header_model::shown_tabs;
use super::tab_pill::{BESIDE_CLOSE, tab_button, tab_close_button, tab_pill_shell};
use super::terminal_tabs::render_terminal_tab_pill;
use sage_gpui_core::browser::{match_pinned_app, render_browser_tab_icon};
use sage_gpui_core::popover::bounds_tracker;
use sage_gpui_core::state::{BrowserTabMeta, RightPaneLens, SubagentTranscriptView};
use sage_gpui_core::theme::{SagePalette, harness_mark};
use sage_gpui_core::ui::{Labeled as _, ghost_icon_button, picks, tinted_icon, words};

fn strip_icon_btn(id: &'static str, icon: impl Into<Icon>, tip: &'static str) -> Button {
    ghost_icon_button(id, icon, tip)
        .debug_selector(move || id.into())
        .tooltip_show_delay(Duration::from_millis(180))
}

/// Running, waiting or stalled, as the color of the dot in a subagent's tab.
fn subagent_dot(view: &SubagentTranscriptView, p: &SagePalette) -> Option<Hsla> {
    if view.stalled && view.ui_state.is_active() || view.ui_state.is_waiting() {
        Some(p.warning)
    } else {
        view.ui_state.is_running_pulse().then_some(p.accent)
    }
}

fn dot(color: Hsla) -> Div {
    let dot = div().size(px(6.0)).rounded_full();
    dot.flex_shrink_0().bg(color)
}

pub(super) fn scroll_tabs(scroll: &ScrollHandle, event: &ScrollEvent, cx: &mut App) {
    let max_x = scroll.max_offset().x;
    if max_x <= px(0.0) {
        return;
    }
    let delta = event.delta.pixel_delta(px(28.0));
    let step = if delta.x.abs() > px(0.1) {
        delta.x
    } else {
        delta.y
    };
    let next = (scroll.offset().x + step).clamp(-max_x, px(0.0));
    scroll.set_offset(point(next, px(0.0)));
    cx.stop_propagation();
}

pub(super) fn render_tab_strip(
    pane: &AgentRightPane,
    reveals_active: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> impl IntoElement + use<> {
    let s = pane.state.read(cx);
    let active = s.right_pane_lens;
    let follow = s.right_pane_follow_latest;
    let expanded = s.right_pane_expanded;
    let new_btn = strip_icon_btn("rp-tab-new", IconName::Plus, "New tab")
        .when(active == RightPaneLens::NewTab, |d| d.bg(p.row_selected))
        .on_click(cx.listener(|pane, _, window, cx| {
            let lens = pane.state.update(cx, |state, cx| {
                let last = state.right_pane_tabs.last().copied();
                let is_new = state.right_pane_lens == RightPaneLens::NewTab;
                state.right_pane_lens = last.filter(|_| is_new).unwrap_or(RightPaneLens::NewTab);
                cx.notify();
                state.right_pane_lens
            });
            if lens == RightPaneLens::NewTab {
                let search = &pane.new_tab_url_input;
                search.update(cx, |input, cx| input.focus(window, cx));
            }
        }));

    // S-029: tabs shrink down to `min_w(84px)` and scroll horizontally on wheel/overflow while
    // `+`, expand, and close stay pinned outside the scroll container.
    let strip_scroll = pane.tab_strip_scroll.clone();
    let terminals = pane.terminal_dock.read(cx).visible_tab_headers();
    let tabs = shown_tabs(&s.right_pane_tabs, active);
    let is_alone = tabs.len() == 1;
    let tabs = tabs.into_iter().flat_map(|lens| {
        if lens != RightPaneLens::Terminal || terminals.is_empty() {
            let closable = lens != RightPaneLens::NewTab || !is_alone;
            let pill = render_tab_pill(pane, lens, lens == active, closable, p, cx);
            return vec![(lens == active, pill)];
        }
        let pills = terminals.iter().map(|(id, label, is_shown, _)| {
            let is_active = active == lens && *is_shown;
            let pill = render_terminal_tab_pill(pane, *id, label.clone(), is_active, p, cx);
            (is_active, pill)
        });
        pills.collect()
    });
    let (is_active, tabs): (Vec<_>, Vec<_>) = tabs.unzip();
    if reveals_active && let Some(active) = is_active.iter().position(|is_active| *is_active) {
        pane.tab_strip_scroll.scroll_to_item(active);
    }
    let tabs = h_flex()
        .id("rp-tab-strip-scroll")
        .debug_selector(|| "rp-tab-strip-scroll".into())
        .flex_1()
        .min_w_0()
        .gap(px(3.0))
        .overflow_x_scroll()
        .track_scroll(&pane.tab_strip_scroll)
        .on_scroll(move |event, _, cx| scroll_tabs(&strip_scroll, event, cx))
        .children(tabs);

    let project_id = s.active_project.as_ref().map(|project| &project.id);
    let hidden = s
        .browser_tabs
        .iter()
        .filter(|tab| tab.project_id.as_ref() != project_id && tab.audible && !tab.muted);
    let hidden: Vec<u64> = hidden.map(|tab| tab.id).collect();
    let mute_hidden = (!hidden.is_empty()).then(|| {
        let tip = "Audio playing in another project — click to mute";
        ghost_icon_button("rp-hidden-project-audio", AssetIcon::Volume2, tip)
            .debug_selector(|| "rp-hidden-project-audio".into())
            .text_color(p.accent)
            .on_click(cx.listener(move |pane, _, _, cx| {
                for id in &hidden {
                    pane.toggle_browser_tab_mute(*id, cx);
                }
            }))
    });
    // S-143: Follow-latest only affects Changes diff auto-selection; hide on other tabs.
    let follow_btn = (active == RightPaneLens::Changes).then(|| {
        let tip = if follow {
            "Following latest change (click to pause)"
        } else {
            "Follow latest change"
        };
        strip_icon_btn("rp-follow-toggle", IconName::Eye, tip)
            .when(follow, |button| button.text_color(p.accent))
            .on_click(picks(&pane.state, |state, _, cx| {
                state.right_pane_follow_latest = !state.right_pane_follow_latest;
                cx.notify();
            }))
    });
    let (expand_icon, expand_tip) = if expanded {
        (IconName::Minimize, "Restore pane")
    } else {
        (IconName::Maximize, "Expand pane")
    };
    let expand_btn = strip_icon_btn("rp-expand-toggle", expand_icon, expand_tip).on_click(picks(
        &pane.state,
        |state, _, cx| {
            state.set_right_pane(state.right_pane_open, !state.right_pane_expanded, cx);
        },
    ));
    let close_btn =
        strip_icon_btn("rp-drawer-close", IconName::Close, "Close pane")
            .on_click(picks(&pane.state, |state, _, cx| {
                state.set_right_pane(false, false, cx)
            }));
    h_flex()
        .h(px(40.0))
        .flex_shrink_0()
        .gap(px(4.0))
        .pl(px(8.0))
        .pr(px(6.0))
        .border_b_1()
        .border_color(p.hairline)
        .child(tabs)
        .child(new_btn)
        .children(mute_hidden)
        .children(follow_btn)
        .child(expand_btn)
        .child(close_btn)
}

fn mute_button(
    tag: &str,
    meta: &BrowserTabMeta,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<Stateful<Div>> {
    let id = meta.id;
    let (icon, tip, color) = match (meta.muted, meta.audible) {
        (true, _) => (AssetIcon::VolumeX, "Unmute tab", p.text_muted),
        (false, true) => (AssetIcon::Volume2, "Mute tab", p.accent),
        (false, false) => return None,
    };
    let mute = cx.listener(move |pane, _, _, cx| pane.toggle_browser_tab_mute(id, cx));
    let icon = tinted_icon(icon, 11.0, color);
    Some(tab_button(tag, "audio", tip, None, icon, p, mute))
}

pub(super) fn pinned_app_of<'a>(
    pane: &'a AgentRightPane,
    meta: &BrowserTabMeta,
) -> Option<&'a PinnedAppRecord> {
    let url = meta.url.as_deref()?;
    match_pinned_app(&pane.pinned_apps_cache, meta.pinned_app_id.as_deref(), url)
}

fn pin_button(
    pane: &AgentRightPane,
    tag: &str,
    meta: &BrowserTabMeta,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Option<(bool, Stateful<Div>)> {
    let is_page = |url: &&str| url.starts_with("http://") || url.starts_with("https://");
    let url = meta.url.as_deref().filter(is_page)?.to_owned();
    let app_id = pinned_app_of(pane, meta).map(|app| app.id.clone());
    let is_pinned = app_id.is_some();
    let (icon, tip, color) = if is_pinned {
        (AssetIcon::PinOff, "Unpin web app", p.accent)
    } else {
        (AssetIcon::Pin, "Pin web app", p.text_muted)
    };
    let id = meta.id;
    let pin = cx.listener(move |pane, _, _, cx| {
        pane.toggle_browser_tab_pin(id, url.clone(), app_id.clone(), cx);
    });
    let icon = tinted_icon(icon, 10.5, color);
    let hidden_at = (!is_pinned).then_some(BESIDE_CLOSE);
    let button = tab_button(tag, "pin", tip, hidden_at, icon, p, pin);
    Some((is_pinned, button))
}

fn render_tab_pill(
    pane: &AgentRightPane,
    lens: RightPaneLens,
    active: bool,
    closable: bool,
    p: &SagePalette,
    cx: &Context<AgentRightPane>,
) -> Stateful<Div> {
    let state = pane.state.read(cx);
    let fg = if active { p.text_primary } else { p.text_muted };
    let plain = |name: &str, icon: AssetIcon| {
        let icon = tinted_icon(icon, 13.0, fg).into_any_element();
        (format!("rp-tab-{lens:?}"), name.to_owned(), icon)
    };
    let mut browser = None;
    let mut subagent = None;
    let (tag, label, icon) = match lens {
        RightPaneLens::Changes => plain("Changes", AssetIcon::FileDiff),
        RightPaneLens::Files => plain("Files", AssetIcon::FolderOpen),
        RightPaneLens::Artifacts => plain("Artifacts", AssetIcon::LayoutDashboard),
        RightPaneLens::Terminal => plain("Terminal", AssetIcon::SquareTerminal),
        RightPaneLens::NewTab => plain("New tab", AssetIcon::Plus),
        RightPaneLens::Browser(id) => {
            browser = state.browser_tab_meta(id);
            let (_, new_tab, globe) = plain("New tab", AssetIcon::Globe);
            let title = browser.map(|meta| pane.browser_label_for_tab(meta, cx));
            let icon = browser.map_or(globe, |meta| {
                render_browser_tab_icon(id, meta.loading, true, meta.url.as_deref(), fg, p)
            });
            let title = title.map(|title| title.trim().to_owned());
            let title = title.filter(|title| !title.is_empty());
            (
                format!("rp-tab-browser-{id}"),
                title.unwrap_or(new_tab),
                icon,
            )
        }
        RightPaneLens::Subagent(id) => {
            subagent = state.right_pane_subagents.get(id);
            let mark = subagent.map_or_else(
                || HarnessMark::from_harness(None, "Agent", None),
                |view| view.identity.mark,
            );
            let label = subagent.map_or("Subagent", |view| &view.role_label);
            let icon = harness_mark(&mark, 12.0, p);
            (format!("rp-tab-subagent-{id}"), label.to_owned(), icon)
        }
    };
    let is_unread = lens == RightPaneLens::Artifacts && !active;
    let unread = (is_unread && pane.focus_tracker.unread_artifacts)
        .then(|| dot(p.accent).id("rp-art-unread-dot"));
    let close = closable.then(|| {
        let close = picks(&pane.state, move |state, _, cx| {
            if lens != RightPaneLens::NewTab {
                state.close_right_pane_tab(lens, cx);
            } else if let Some(&last) = state.right_pane_tabs.last() {
                state.right_pane_lens = last;
                cx.notify();
            }
        });
        tab_close_button(&tag, active, p, close)
    });
    let tip = subagent.map(|view| view.identity.tooltip_for_state(view.ui_state));
    let focus = active.then_some(&pane.active_tab_focus);
    let mute = browser.and_then(|meta| mute_button(&tag, meta, p, cx));
    let pin = browser.and_then(|meta| pin_button(pane, &tag, meta, p, cx));
    let (unpin, pin): (Vec<_>, Vec<_>) = pin.into_iter().partition(|(is_pinned, _)| *is_pinned);
    let standing: Vec<_> = mute
        .into_iter()
        .chain(unpin.into_iter().map(|(_, unpin)| unpin))
        .collect();
    tab_pill_shell(&tag, &label, focus, standing.len(), p)
        .when_some(tip, |pill, tip| pill.labeled(tip))
        .when_some(browser, |pill, meta| {
            let id = meta.id;
            let bounds = pane.browser_hover.tab_bounds.get(&id).cloned();
            pill.children(bounds.map(bounds_tracker))
                .on_hover(cx.listener(move |pane, hovered, _, cx| {
                    pane.on_browser_tab_hover(id, *hovered, cx);
                }))
        })
        .on_click(cx.listener(move |pane, _, _, cx| {
            pane.state
                .update(cx, |state, cx| state.open_right_pane_lens(lens, cx));
            pane.open_popover = None;
            pane.browser_hover.hovered_tab = None;
            if lens == RightPaneLens::Artifacts {
                pane.focus_tracker.unread_artifacts = false;
            }
            cx.notify();
        }))
        .child(icon)
        .children(standing)
        .child(words(12.0, fg, label).flex_1().min_w_0().truncate())
        .children(subagent.and_then(|view| subagent_dot(view, p)).map(dot))
        .children(unread)
        .children(pin.into_iter().map(|(_, pin)| pin))
        .children(close)
}
