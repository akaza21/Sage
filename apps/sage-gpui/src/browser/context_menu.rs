//! Page right-click context menu (`R7`/`R8`, `P3-17`, `W49-P3-7`, ref `19-page-context-menu.png`,
//! `20-selection-context-menu.png`, with the sole ~100 ms fade-in per `M3`).

mod nav_history;
pub(super) use nav_history::{NavHistoryEntry, NavHistoryMenu, render_nav_history_popover};
pub(in crate::browser) use nav_history::{dismiss_menu_popover, nav_icon_btn};

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, ClipboardItem, Context, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use crate::popover::{
    BoundsCell, PopoverAnchor, PopoverPlacement, bounds_tracker, clamp_popover_rect,
    popover_menu_row_shell, popover_surface,
};
use crate::state::DRAFT_CHAT_KEY;
use crate::theme::SagePalette;

use super::BrowserPane;
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;

#[derive(Debug, Clone, Default)]
pub(super) struct PageContextHit {
    pub link_url: Option<String>,
    pub link_text: String,
    pub selected_text: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct PageContextMenuState {
    pub local_pos: (f32, f32),
    pub hit: PageContextHit,
    pub seq: u64,
    pub menu_bounds: BoundsCell,
    pub container_bounds: BoundsCell,
}

impl BrowserPane {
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
                seq,
                ..Default::default()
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

fn ctx_row(
    id: &'static str,
    label: impl Into<SharedString>,
    enabled: bool,
    p: &SagePalette,
    cx: &mut Context<BrowserPane>,
    on_run: impl Fn(&mut BrowserPane, &mut Window, &mut Context<BrowserPane>) + 'static,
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
        .when(enabled, |d| {
            d.on_click(cx.listener(move |t, _, w, cx| {
                t.dismiss_pane_popovers(cx);
                on_run(t, w, cx);
            }))
        })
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
    let mut rows = 3usize;
    let mut seps = 2usize;
    let mut card = popover_surface(&p)
        .debug_selector(|| "browser-page-context-menu".into())
        .relative()
        .w(px(214.0))
        .p(px(4.0))
        .child(bounds_tracker(state.menu_bounds.clone()))
        .child(ctx_row(
            "browser-ctx-ask",
            ask_label,
            true,
            &p,
            cx,
            move |t, _, cx| {
                t.ask_harness_from_context(&ask_hit, cx);
            },
        ))
        .child(ctx_row(
            "browser-ctx-annotate",
            "Annotate",
            true,
            &p,
            cx,
            |t, w, cx| {
                t.enter_comment_mode(false, w, cx);
            },
        ))
        .child(sep());
    if hit.link_url.is_some() || has_sel {
        if let Some(href) = hit.link_url {
            rows += 5;
            seps += 1;
            let (h1, h2, h3) = (href.clone(), href.clone(), href.clone());
            let link_copy = if !hit.link_text.trim().is_empty() {
                hit.link_text.clone()
            } else {
                href.clone()
            };
            card = card
                .child(ctx_row(
                    "browser-ctx-open-tab",
                    "Open in new tab",
                    true,
                    &p,
                    cx,
                    move |t, _, cx| {
                        let opener = t.browser_tab_id;
                        t.state.update(cx, |s, cx| {
                            let pid = s.active_project.as_ref().map(|p| p.id.clone());
                            s.open_browser_tab_background_after(opener, pid, Some(h1.clone()), cx);
                        });
                    },
                ))
                .child(ctx_row(
                    "browser-ctx-open-ext",
                    "Open in external browser",
                    true,
                    &p,
                    cx,
                    move |t, _, cx| t.open_external(h2.clone(), cx),
                ))
                .child(ctx_row(
                    "browser-ctx-save-link",
                    "Save link as…",
                    true,
                    &p,
                    cx,
                    move |t, _, cx| t.dispatch_save_link_as(h3.clone(), cx),
                ))
                .child(sep())
                .child(ctx_row(
                    "browser-ctx-copy-link",
                    "Copy link address",
                    true,
                    &p,
                    cx,
                    move |t, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(href.clone()));
                        t.toast("Link address copied.", false, cx);
                    },
                ))
                .when(!has_sel, |c| {
                    c.child(ctx_row(
                        "browser-ctx-copy-link-text",
                        "Copy",
                        true,
                        &p,
                        cx,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(link_copy.clone()));
                        },
                    ))
                });
        }
        if has_sel {
            rows += 1;
            let sel = hit.selected_text;
            card = card.child(
                ctx_row(
                    "browser-ctx-copy-text",
                    "Copy",
                    true,
                    &p,
                    cx,
                    move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel.clone()));
                    },
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child("Ctrl+C"),
                ),
            );
        }
    } else {
        rows += 3;
        card = card
            .child(ctx_row(
                "browser-ctx-back",
                "Back",
                pane.can_go_back,
                &p,
                cx,
                |t, _, cx| {
                    t.go_back(cx);
                },
            ))
            .child(ctx_row(
                "browser-ctx-fwd",
                "Forward",
                pane.can_go_forward,
                &p,
                cx,
                |t, _, cx| {
                    t.go_forward(cx);
                },
            ))
            .child(ctx_row(
                "browser-ctx-reload",
                "Reload",
                true,
                &p,
                cx,
                |t, w, cx| {
                    t.reload_page(w, cx);
                },
            ));
    }
    card = card.child(sep()).child(ctx_row(
        "browser-ctx-inspect",
        "Inspect",
        true,
        &p,
        cx,
        |t, _, cx| {
            if !t.console.open {
                t.toggle_console_drawer(cx);
            }
        },
    ));
    let est_h = rows as f32 * 28.0 + seps as f32 * 9.0 + 8.0;
    let menu_h = state
        .menu_bounds
        .get()
        .map(|b| f32::from(b.size.height))
        .filter(|h| *h > 16.0)
        .unwrap_or(est_h);
    let (sb, fb) = (pane.surface_bounds.get(), pane.frame_bounds.get());
    let header_h = sb
        .zip(state.container_bounds.get())
        .map_or(0.0, |(s, c)| f32::from(s.origin.y - c.origin.y).max(0.0));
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
        height: menu_h,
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
