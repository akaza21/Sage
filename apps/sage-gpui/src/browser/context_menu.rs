//! Page right-click context menu (`R7`/`R8`, `P3-17`, `W49-P3-7`, ref `19-page-context-menu.png`,
//! `20-selection-context-menu.png`, with the sole ~100 ms fade-in per `M3`).

mod nav_history;
pub(super) use nav_history::{NavHistoryEntry, NavHistoryMenu, render_nav_history_popover};
pub(in crate::browser) use nav_history::{dismiss_menu_popover, nav_icon_btn};

use gpui::{AnyElement, App, ClipboardItem, Context, SharedString, Window, point, px};
use sage_browser::render_page_prompt;

use crate::state::{DRAFT_CHAT_KEY, citation_format::PAGE_LABEL};
use crate::theme::SagePalette;

use super::BrowserPane;
use super::viewport_hygiene::sanitize_url_for_prompt;
use super::worker::WorkerCommand;
use crate::ui::{ContextMenu, ContextMenuItem, copy_and_toast};

pub(super) const PAGE_MENU_ID: &str = "browser-page-context-menu";

#[derive(Debug, Clone, Default)]
pub(super) struct PageContextHit {
    pub link_url: Option<String>,
    pub selected_text: String,
}

#[derive(Debug, Clone, Default)]
pub(super) struct PageContextMenuState {
    pub local_pos: (f32, f32),
    pub hit: PageContextHit,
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
            self.page_context_menu = Some(PageContextMenuState {
                local_pos,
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
        let title = self.tab_title().unwrap_or_else(|| host.clone());
        let title = sage_browser::redact_console(&title);
        let (label, detail) = if selected.is_empty() {
            (format!("{PAGE_LABEL}{title}"), format!("{title} ({host})"))
        } else {
            let start = selected.chars().take(48).collect();
            (format!("Selection @ {host}"), start)
        };
        let mut payload = String::new();
        render_page_prompt(&mut payload, &url, &title, &selected);
        let payload = payload.trim_start().to_owned();
        let chat_key = self
            .state
            .read(cx)
            .active_chat_id
            .clone()
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        self.state.update(cx, |s, cx| {
            let _ =
                s.push_rich_context_chip(&chat_key, label, payload, vec![detail], Vec::new(), cx);
            cx.notify();
        });
    }
}

/// Renders the ChatGPT-parity page right-click menu (`R7`/`R8`) with ~100 ms fade-in (`M3`).
pub(super) fn render_page_context_menu(
    pane: &BrowserPane,
    state: &PageContextMenuState,
    p: SagePalette,
    window: &mut Window,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let hit = state.hit.clone();
    let has_sel = !hit.selected_text.trim().is_empty();
    let ask_hit = hit.clone();
    let mut groups = vec![vec![
        pane_item(
            "browser-ctx-ask",
            pane.ask_harness_label(cx),
            cx,
            move |t, _, cx| {
                t.ask_harness_from_context(&ask_hit, cx);
            },
        ),
        pane_item("browser-ctx-annotate", "Annotate", cx, |t, w, cx| {
            t.enter_comment_mode(false, w, cx);
        }),
    ]];
    let mut copying = Vec::new();
    if let Some(href) = hit.link_url.clone() {
        let (h1, h2, h3) = (href.clone(), href.clone(), href.clone());
        groups.push(vec![
            pane_item(
                "browser-ctx-open-tab",
                "Open in new tab",
                cx,
                move |t, _, cx| {
                    let opener = t.browser_tab_id;
                    t.state.update(cx, |s, cx| {
                        let pid = s.active_project.as_ref().map(|p| p.id.clone());
                        s.open_browser_tab_background_after(opener, pid, Some(h1.clone()), cx);
                    });
                },
            ),
            pane_item(
                "browser-ctx-open-ext",
                "Open in external browser",
                cx,
                move |t, _, cx| t.open_external(h2.clone(), cx),
            ),
            pane_item(
                "browser-ctx-save-link",
                "Save link as…",
                cx,
                move |t, _, cx| {
                    t.dispatch_save_link_as(h3.clone(), cx);
                },
            ),
        ]);
        copying.push(pane_item(
            "browser-ctx-copy-link",
            "Copy link address",
            cx,
            move |t, _, cx| copy_and_toast(&t.state, href.clone(), "Link address copied.", cx),
        ));
    }
    if has_sel {
        let sel = hit.selected_text;
        let copy = pane_item("browser-ctx-copy-text", "Copy", cx, move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(sel.clone()));
        });
        copying.push(copy.keys(crate::platform::label("Cmd+C", "Ctrl+C")));
    }
    if copying.is_empty() {
        copying = vec![
            pane_item("browser-ctx-back", "Back", cx, |t, _, cx| t.go_back(cx))
                .only_if(pane.can_go_back),
            pane_item("browser-ctx-fwd", "Forward", cx, |t, _, cx| {
                t.go_forward(cx)
            })
            .only_if(pane.can_go_forward),
            pane_item("browser-ctx-reload", "Reload", cx, |t, w, cx| {
                t.reload_page(w, cx)
            }),
        ];
    }
    groups.push(copying);
    groups.push(vec![pane_item(
        "browser-ctx-inspect",
        "Inspect",
        cx,
        |t, _, cx| {
            if !t.console.open {
                t.toggle_console_drawer(cx);
            }
        },
    )]);
    let page = pane.frame_bounds.get().or(pane.surface_bounds.get());
    let (x, y) = state.local_pos;
    let at = page.unwrap_or_default().origin + point(px(x), px(y));
    let this = cx.weak_entity();
    let close = move |cx: &mut App| {
        this.update(cx, |pane, cx| pane.dismiss_pane_popovers(cx))
            .unwrap_or(false)
    };
    ContextMenu::new(PAGE_MENU_ID, at.into(), groups)
        .width(214.0)
        .fades_in()
        .render(p, window, close, cx)
}

fn pane_item(
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &Context<BrowserPane>,
    run: impl Fn(&mut BrowserPane, &mut Window, &mut Context<BrowserPane>) + 'static,
) -> ContextMenuItem {
    let pane = cx.weak_entity();
    ContextMenuItem::new(id, label, move |window, cx| {
        let _ = pane.update(cx, |pane, cx| run(pane, window, cx));
    })
}
