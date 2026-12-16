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

use crate::popover::{popover_menu_row_shell, popover_surface, render_anchored_popover};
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
        if self.mode.is_artifact_sandbox() {
            return;
        }
        if self.worker.is_none() {
            return;
        }
        self.dismiss_pane_popovers(cx);
        let seq = self.nav_seq;
        if let Some(worker) = &self.worker {
            worker.submit_command(seq, WorkerCommand::ListNavHistory { forward });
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
        css_x: f64,
        css_y: f64,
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
                WorkerCommand::PageContextHitTest {
                    x: css_x,
                    y: css_y,
                    local_pos,
                },
            );
        } else {
            self.page_context_seq = self.page_context_seq.wrapping_add(1);
            self.page_context_menu = Some(PageContextMenuState {
                local_pos,
                hit: PageContextHit::default(),
                seq: self.page_context_seq,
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
        let selected = hit.selected_text.trim();
        let (label, payload, details) = if !selected.is_empty() {
            let preview: String = selected.chars().take(48).collect();
            (
                format!("Selection @ {host}"),
                format!("Selected text from {url}:\n{selected}"),
                vec![preview],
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
            if s.push_rich_context_chip(&chat_key, label, payload, details, Vec::new(), cx) {
                s.push_toast("Attached page context to chat.", false);
            }
            cx.notify();
        });
    }
}

/// Renders the Back/Forward right-click history dropdown (`T3`, ref `21-back-history.png`).
pub(super) fn render_nav_history_popover(
    menu: &NavHistoryMenu,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let mut card = popover_surface(&p)
        .debug_selector(|| "browser-nav-history-popover".into())
        .w(px(260.0))
        .max_h(px(280.0))
        .p(px(4.0))
        .gap(px(2.0));
    for (idx, item) in menu.entries.iter().take(12).enumerate() {
        let entry_id = item.id;
        let label = if item.title.trim().is_empty() {
            super::omnibox::format_display_url(&item.url, false)
        } else {
            item.title.clone()
        };
        card = card.child(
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
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.navigate_to_history_entry(entry_id, cx);
                })),
        );
    }
    let left = if menu.forward { 36.0 } else { 8.0 };
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        "browser-nav-history",
        div().absolute().top(px(44.0)).left(px(left)),
        card.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let was = this.nav_history_menu.take().is_some();
                if was {
                    cx.notify();
                }
                was
            })
        },
        cx,
    )
}

fn ctx_row(
    id: &'static str,
    label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    enabled: bool,
    p: &SagePalette,
) -> gpui::Stateful<gpui::Div> {
    let fg = if enabled {
        p.text_body
    } else {
        p.text_disabled
    };
    h_flex()
        .id(id)
        .debug_selector(move || id.into())
        .h(px(28.0))
        .w_full()
        .px(px(10.0))
        .rounded(px(6.0))
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .when(enabled, |d| d.cursor_pointer().hover(|h| h.bg(p.row_hover)))
        .child(div().text_size(px(12.5)).text_color(fg).child(label.into()))
        .when_some(shortcut, |d, sc| {
            d.child(div().text_size(px(11.0)).text_color(p.text_muted).child(sc))
        })
}

fn sep(p: &SagePalette) -> gpui::Div {
    div().h(px(1.0)).mx(px(6.0)).my(px(4.0)).bg(p.hairline)
}

/// Renders the ChatGPT-parity page right-click menu (`R7`/`R8`) with ~100 ms fade-in (`M3`).
pub(super) fn render_page_context_menu(
    pane: &BrowserPane,
    state: &PageContextMenuState,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let ask_label = pane.ask_harness_label(cx);
    let hit = state.hit.clone();
    let hit_ask = hit.clone();
    let link_url = hit.link_url.clone();
    let selected_text = hit.selected_text.clone();
    let has_link_or_sel = link_url.is_some() || !selected_text.trim().is_empty();

    let mut card = popover_surface(&p)
        .debug_selector(|| "browser-page-context-menu".into())
        .w(px(214.0))
        .p(px(4.0))
        .child(
            ctx_row("browser-ctx-ask", ask_label, None, true, &p).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.dismiss_pane_popovers(cx);
                    this.ask_harness_from_context(&hit_ask, cx);
                },
            )),
        )
        .child(
            ctx_row("browser-ctx-annotate", "Annotate", None, true, &p).on_click(cx.listener(
                |this, _, window, cx| {
                    this.dismiss_pane_popovers(cx);
                    if !this.comment_mode {
                        this.toggle_comment_mode(window, cx);
                    }
                },
            )),
        )
        .child(sep(&p));

    if has_link_or_sel {
        if let Some(href) = link_url.clone() {
            let href_tab = href.clone();
            let href_ext = href.clone();
            let href_copy = href.clone();
            card = card
                .child(
                    ctx_row("browser-ctx-open-tab", "Open in new tab", None, true, &p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.dismiss_pane_popovers(cx);
                            this.state.update(cx, |s, cx| {
                                s.open_new_browser_tab(Some(href_tab.clone()), cx);
                            });
                        }),
                    ),
                )
                .child(
                    ctx_row(
                        "browser-ctx-open-ext",
                        "Open in external browser",
                        None,
                        true,
                        &p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dismiss_pane_popovers(cx);
                        this.open_external(href_ext.clone(), cx);
                    })),
                )
                .child(sep(&p))
                .child(
                    ctx_row("browser-ctx-copy-link", "Copy link address", None, true, &p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.dismiss_pane_popovers(cx);
                            cx.write_to_clipboard(ClipboardItem::new_string(href_copy.clone()));
                            this.toast("Link address copied.", false, cx);
                        }),
                    ),
                );
        }
        if !selected_text.trim().is_empty() {
            let sel = selected_text.clone();
            card = card.child(
                ctx_row("browser-ctx-copy-text", "Copy", Some("Ctrl+C"), true, &p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.dismiss_pane_popovers(cx);
                        cx.write_to_clipboard(ClipboardItem::new_string(sel.clone()));
                    }),
                ),
            );
        }
        card = card.child(sep(&p));
    } else {
        let back_on = pane.can_go_back;
        let fwd_on = pane.can_go_forward;
        card = card
            .child(
                ctx_row("browser-ctx-back", "Back", None, back_on, &p).when(back_on, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_pane_popovers(cx);
                        this.go_back(cx);
                    }))
                }),
            )
            .child(
                ctx_row("browser-ctx-fwd", "Forward", None, fwd_on, &p).when(fwd_on, |d| {
                    d.on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_pane_popovers(cx);
                        this.go_forward(cx);
                    }))
                }),
            )
            .child(
                ctx_row("browser-ctx-reload", "Reload", None, true, &p).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.dismiss_pane_popovers(cx);
                        this.reload_page(window, cx);
                    },
                )),
            )
            .child(sep(&p));
    }

    card = card.child(
        ctx_row("browser-ctx-inspect", "Inspect", None, true, &p).on_click(cx.listener(
            |this, _, _, cx| {
                this.dismiss_pane_popovers(cx);
                if !this.console.open {
                    this.toggle_console_drawer(cx);
                }
            },
        )),
    );

    let (max_w, max_h) = pane.frame_bounds.get().map_or((640.0, 440.0), |b| {
        (f32::from(b.size.width), f32::from(b.size.height))
    });
    let left = state.local_pos.0.clamp(8.0, (max_w - 222.0).max(8.0));
    let top = (44.0 + state.local_pos.1).clamp(44.0, (max_h - 180.0).max(44.0));
    let animated = card.with_animation(
        SharedString::from(format!("browser-ctx-fade-{}", state.seq)),
        Animation::new(Duration::from_millis(100)),
        |el, delta| el.opacity(0.2 + 0.8 * delta),
    );
    let dismiss_ent = cx.entity();
    render_anchored_popover(
        "browser-page-context",
        div().absolute().top(px(top)).left(px(left)),
        animated.into_any_element(),
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                let was = this.page_context_menu.take().is_some();
                if was {
                    cx.notify();
                }
                was
            })
        },
        cx,
    )
}
