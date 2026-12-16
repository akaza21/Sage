//! Browser right-click Back/Forward history menu (`T3`, ref `21-back-history.png`) and
//! page right-click context menu (`R7`/`R8`, ref `19-page-context-menu.png`,
//! `20-selection-context-menu.png`, with the sole ~100 ms fade-in per `M3`).

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, ClipboardItem, Context, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use crate::popover::{
    PopoverAnchor, PopoverPlacement, clamp_popover_rect, popover_menu_row_shell, popover_surface,
    render_anchored_popover,
};
use crate::state::DRAFT_CHAT_KEY;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NavHistoryEntry {
    pub id: i64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub(super) struct NavHistoryMenu {
    pub forward: bool,
    pub entries: Vec<NavHistoryEntry>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct PageContextHit {
    pub link_url: Option<String>,
    pub selected_text: String,
}

#[derive(Debug, Clone)]
pub(super) struct PageContextMenuState {
    pub local_pos: (f32, f32),
    pub hit: PageContextHit,
    pub seq: u64,
}

impl BrowserPane {
    pub(super) fn open_nav_history_menu(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.mode.is_artifact_sandbox() && self.worker.is_some() {
            self.dismiss_pane_popovers(cx);
            if let Some(w) = &self.worker {
                w.submit_command(self.nav_seq, WorkerCommand::ListNavHistory { forward });
            }
        }
    }

    pub(super) fn navigate_to_history_entry(&mut self, entry_id: i64, cx: &mut Context<Self>) {
        self.nav_history_menu = None;
        crate::popover::PopoverDismissRegistry::unregister("browser-nav-history", cx);
        if self.worker.is_some() {
            let seq = self.bump_nav_seq();
            self.nav.loading = true;
            if let Some(worker) = &self.worker {
                worker.submit_command(seq, WorkerCommand::GoToHistoryEntry(entry_id));
            }
            self.sync_tab_meta(cx);
        }
        cx.notify();
    }

    pub(super) fn request_page_context_menu(
        &mut self,
        x: f64,
        y: f64,
        local_pos: (f32, f32),
        cx: &mut Context<Self>,
    ) {
        if self.mode.is_artifact_sandbox() {
            return;
        }
        self.dismiss_pane_popovers(cx);
        if let Some(worker) = &self.worker {
            worker.submit_command(
                self.nav_seq,
                WorkerCommand::PageContextHitTest { x, y, local_pos },
            );
        } else {
            self.page_context_seq = self.page_context_seq.wrapping_add(1);
            let seq = self.page_context_seq;
            self.page_context_menu = Some(PageContextMenuState {
                local_pos,
                hit: PageContextHit::default(),
                seq,
            });
            cx.notify();
        }
    }

    fn ask_harness_from_context(&mut self, hit: &PageContextHit, cx: &mut Context<Self>) {
        let url = self
            .current_url
            .as_deref()
            .map(sanitize_url_for_prompt)
            .unwrap_or_default();
        let host = url::Url::parse(&url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_else(|| "page".to_owned());
        let selected = sage_browser::redact_console(hit.selected_text.trim());
        let (label, payload, details) = if !selected.trim().is_empty() {
            let s = selected.trim();
            (
                format!("Selection @ {host}"),
                format!("Selected text from {url}:\n{s}"),
                vec![s.chars().take(48).collect()],
            )
        } else {
            let title = self.tab_title().unwrap_or_else(|| host.clone());
            (
                format!("Page: {title}"),
                format!("Current browser page: {title} ({url})"),
                vec![format!("{title} ({host})")],
            )
        };
        let chat_key = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        self.state.update(cx, |s, cx| {
            let _ = s.push_rich_context_chip(&chat_key, label, payload, details, Vec::new(), cx);
            cx.notify();
        });
    }
}

fn dismiss_menu_popover(
    key: &'static str,
    anchor: gpui::Div,
    body: AnyElement,
    clear: fn(&mut BrowserPane) -> bool,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let ent = cx.entity();
    render_anchored_popover(
        key,
        anchor,
        body,
        move |cx| {
            ent.update(cx, |this, cx| {
                let was = clear(this);
                was.then(|| cx.notify());
                was
            })
        },
        cx,
    )
}

/// Renders the Back/Forward right-click history dropdown (`T3`, ref `21-back-history.png`).
pub(super) fn render_nav_history_popover(
    menu: &NavHistoryMenu,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let rows: Vec<_> = menu
        .entries
        .iter()
        .filter(|e| {
            let u = e.url.trim();
            !u.is_empty() && !u.eq_ignore_ascii_case("about:blank")
        })
        .take(12)
        .enumerate()
        .map(|(idx, item)| {
            let id = item.id;
            let label = if item.title.trim().is_empty() {
                super::omnibox::format_display_url(&item.url, false)
            } else {
                item.title.clone()
            };
            popover_menu_row_shell(SharedString::from(format!("browser-nav-hist-{idx}")), &p)
                .child(super::favicons::render_site_favicon(
                    Some(&item.url),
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
                        .child(label),
                )
                .on_click(cx.listener(move |t, _, _, cx| t.navigate_to_history_entry(id, cx)))
        })
        .collect();
    if rows.is_empty() {
        return div().into_any_element();
    }
    let card = popover_surface(&p)
        .debug_selector(|| "browser-nav-history-popover".into())
        .w(px(260.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0))
        .children(rows);
    dismiss_menu_popover(
        "browser-nav-history",
        div()
            .absolute()
            .top(px(44.0))
            .left(px(if menu.forward { 36.0 } else { 8.0 })),
        card.into_any_element(),
        |this| this.nav_history_menu.take().is_some(),
        cx,
    )
}

fn ctx_row(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let fg = if enabled {
        p.text_body
    } else {
        p.text_disabled
    };
    let base = if enabled {
        popover_menu_row_shell(id, p)
    } else {
        h_flex().id(id).h(px(28.0)).px(px(10.0)).items_center()
    };
    base.debug_selector(move || id.into())
        .justify_between()
        .gap(px(12.0))
        .child(div().text_size(px(12.5)).text_color(fg).child(label.into()))
}

/// Renders the ChatGPT-parity page right-click menu (`R7`/`R8`) with ~100 ms fade-in (`M3`).
pub(super) fn render_page_context_menu(
    pane: &BrowserPane,
    state: &PageContextMenuState,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let hit = state.hit.clone();
    let has_sel = !hit.selected_text.trim().is_empty();
    let ask_label = pane.ask_harness_label(cx);
    let ask_hit = hit.clone();
    let sep = || div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline);
    let (mut rows, mut seps) = (3usize, 2usize);
    let mut card = popover_surface(&p)
        .debug_selector(|| "browser-page-context-menu".into())
        .w(px(214.0))
        .p(px(4.0))
        .child(
            ctx_row("browser-ctx-ask", ask_label, true, &p).on_click(cx.listener(
                move |t, _, _, cx| {
                    t.dismiss_pane_popovers(cx);
                    t.ask_harness_from_context(&ask_hit, cx);
                },
            )),
        )
        .child(
            ctx_row("browser-ctx-annotate", "Annotate", true, &p).on_click(cx.listener(
                |t, _, w, cx| {
                    t.dismiss_pane_popovers(cx);
                    if !t.comment_mode {
                        t.toggle_comment_mode(w, cx);
                    }
                },
            )),
        )
        .child(sep());
    if hit.link_url.is_some() || has_sel {
        if let Some(href) = hit.link_url {
            let (h1, h2) = (href.clone(), href.clone());
            (rows, seps) = (rows + 3, seps + 1);
            card = card
                .child(
                    ctx_row("browser-ctx-open-tab", "Open in new tab", true, &p).on_click(
                        cx.listener(move |t, _, _, cx| {
                            t.dismiss_pane_popovers(cx);
                            t.state
                                .update(cx, |s, cx| s.open_new_browser_tab(Some(h1.clone()), cx));
                        }),
                    ),
                )
                .child(
                    ctx_row("browser-ctx-open-ext", "Open in external browser", true, &p).on_click(
                        cx.listener(move |t, _, _, cx| {
                            t.dismiss_pane_popovers(cx);
                            t.open_external(h2.clone(), cx);
                        }),
                    ),
                )
                .child(sep())
                .child(
                    ctx_row("browser-ctx-copy-link", "Copy link address", true, &p).on_click(
                        cx.listener(move |t, _, _, cx| {
                            t.dismiss_pane_popovers(cx);
                            cx.write_to_clipboard(ClipboardItem::new_string(href.clone()));
                            t.toast("Link address copied.", false, cx);
                        }),
                    ),
                );
        }
        if has_sel {
            rows += 1;
            let sel = hit.selected_text;
            card = card.child(
                ctx_row("browser-ctx-copy-text", "Copy", true, &p)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(p.text_muted)
                            .child("Ctrl+C"),
                    )
                    .on_click(cx.listener(move |t, _, _, cx| {
                        t.dismiss_pane_popovers(cx);
                        cx.write_to_clipboard(ClipboardItem::new_string(sel.clone()));
                    })),
            );
        }
    } else {
        rows += 3;
        card = card
            .child(
                ctx_row("browser-ctx-back", "Back", pane.can_go_back, &p).when(
                    pane.can_go_back,
                    |d| {
                        d.on_click(cx.listener(|t, _, _, cx| {
                            t.dismiss_pane_popovers(cx);
                            t.go_back(cx);
                        }))
                    },
                ),
            )
            .child(
                ctx_row("browser-ctx-fwd", "Forward", pane.can_go_forward, &p).when(
                    pane.can_go_forward,
                    |d| {
                        d.on_click(cx.listener(|t, _, _, cx| {
                            t.dismiss_pane_popovers(cx);
                            t.go_forward(cx);
                        }))
                    },
                ),
            )
            .child(
                ctx_row("browser-ctx-reload", "Reload", true, &p).on_click(cx.listener(
                    |t, _, w, cx| {
                        t.dismiss_pane_popovers(cx);
                        t.reload_page(w, cx);
                    },
                )),
            );
    }
    card = card.child(sep()).child(
        ctx_row("browser-ctx-inspect", "Inspect", true, &p).on_click(cx.listener(|t, _, _, cx| {
            t.dismiss_pane_popovers(cx);
            if !t.console.open {
                t.toggle_console_drawer(cx);
            }
        })),
    );
    let est_h = (rows as f32) * 28.0 + (seps as f32) * 9.0 + 10.0;
    let header_h = if pane.device_toolbar_open { 78.0 } else { 44.0 };
    let (sb, fb) = (pane.surface_bounds.get(), pane.frame_bounds.get());
    let (pane_w, pane_h) = sb.or(fb).map_or((640.0, 440.0), |b| {
        (f32::from(b.size.width), f32::from(b.size.height))
    });
    let (off_x, off_y) = sb.zip(fb).map_or((0.0, 0.0), |(s, f)| {
        (
            f32::from(f.origin.x - s.origin.x).max(0.0),
            f32::from(f.origin.y - s.origin.y).max(0.0),
        )
    });
    let pos = clamp_popover_rect(PopoverPlacement {
        anchor: PopoverAnchor::Cursor(
            off_x + state.local_pos.0,
            header_h + off_y + state.local_pos.1,
        ),
        width: 214.0,
        height: est_h,
        viewport_w: pane_w,
        viewport_h: header_h + pane_h,
        container_origin: (0.0, 0.0),
        min_left: 8.0,
        prefer_below: true,
        center_horizontally: false,
        gap_above: 0.0,
        gap_below: 0.0,
    });
    let animated = card.with_animation(
        SharedString::from(format!("browser-ctx-fade-{}", state.seq)),
        Animation::new(Duration::from_millis(100)),
        |el, delta| el.opacity(0.2 + 0.8 * delta),
    );
    let anchor = div()
        .absolute()
        .top(px(pos.top.max(header_h)))
        .left(px(pos.left));
    dismiss_menu_popover(
        "browser-page-context",
        anchor,
        animated.into_any_element(),
        |this| this.page_context_menu.take().is_some(),
        cx,
    )
}
