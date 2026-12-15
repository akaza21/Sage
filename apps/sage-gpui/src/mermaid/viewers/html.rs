//! Lazy sandboxed HTML artifact viewer (`Preview | Source`) with zero idle RAM.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, ViewElement, Window, div,
    prelude::*, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use super::super::card::copy_toast;
use super::super::export::{export_raw_bytes, sanitize_filename_stem};
use super::code::render_code_viewer;
pub use super::html_sandbox::{
    ARTIFACT_TOKEN_HEADER, EphemeralHtmlServer, MAX_HTML_BYTES, SANDBOX_HTTP_CSP, SANDBOX_META_CSP,
    build_sandboxed_html_data_url, inject_sandbox_csp, validate_html_artifact,
};
use super::html_sandbox::{extract_html_title, extract_text_preview};
use crate::browser::BrowserPane;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HtmlMode {
    #[default]
    Preview,
    Source,
}

#[derive(Default)]
struct HtmlViewerState {
    mode: HtmlMode,
    browser: Option<Entity<BrowserPane>>,
    server: Option<EphemeralHtmlServer>,
    live_error: Option<String>,
}

impl HtmlViewerState {
    fn stop_live(&mut self) {
        self.browser = None;
        self.server = None;
        self.live_error = None;
    }
}

struct HtmlViewerView {
    id: String,
    title: String,
    source: String,
    state: Entity<WorkbenchState>,
    palette: SagePalette,
}

impl RenderOnce for HtmlViewerView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (p, id) = (self.palette, self.id);
        let hs = window.use_keyed_state(
            SharedString::from(format!("html-viewer-state-{id}")),
            cx,
            |_, _| HtmlViewerState::default(),
        );
        let (mode, browser, live_error) = {
            let st = hs.read(cx);
            (st.mode, st.browser.clone(), st.live_error.clone())
        };
        let validation = validate_html_artifact(&self.source);
        let (copy_src, copy_wb) = (self.source.clone(), self.state.clone());
        let (exp_src, exp_title, exp_wb) =
            (self.source.clone(), self.title.clone(), self.state.clone());

        let header = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .bg(p.subcard)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(p.row_selected)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.accent_text)
                            .child("HTML"),
                    )
                    .child(
                        h_flex()
                            .p(px(2.0))
                            .gap(px(2.0))
                            .rounded(px(6.0))
                            .bg(p.card)
                            .border_1()
                            .border_color(p.hairline)
                            .child(html_mode_pill(
                                format!("{id}-html-prev"),
                                "Preview",
                                mode == HtmlMode::Preview,
                                HtmlMode::Preview,
                                hs.clone(),
                                p,
                            ))
                            .child(html_mode_pill(
                                format!("{id}-html-src"),
                                "Source",
                                mode == HtmlMode::Source,
                                HtmlMode::Source,
                                hs.clone(),
                                p,
                            )),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(4.0))
                    .items_center()
                    .when(browser.is_some(), |r| {
                        let hs_stop = hs.clone();
                        r.child(
                            Button::new(SharedString::from(format!("{id}-html-stop")))
                                .xsmall()
                                .ghost()
                                .label("Stop")
                                .tooltip("Stop sandboxed preview and release memory")
                                .on_click(move |_, _, cx| {
                                    hs_stop.update(cx, |s, cx| {
                                        s.stop_live();
                                        cx.notify();
                                    });
                                }),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("{id}-html-copy")))
                            .xsmall()
                            .ghost()
                            .compact()
                            .icon(IconName::Copy)
                            .tooltip("Copy HTML")
                            .on_click(move |_, _, cx| {
                                copy_toast(
                                    copy_src.clone(),
                                    "Copied HTML source",
                                    copy_wb.clone(),
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("{id}-html-exp")))
                            .xsmall()
                            .ghost()
                            .label("Export")
                            .tooltip("Export .html file")
                            .on_click(move |_, window, cx| {
                                let name = format!("{}.html", sanitize_filename_stem(&exp_title));
                                export_raw_bytes(
                                    exp_src.as_bytes().to_vec(),
                                    &name,
                                    "HTML",
                                    exp_wb.clone(),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );

        let body: AnyElement = if mode == HtmlMode::Source {
            render_code_viewer(
                format!("{id}-html-code"),
                &self.title,
                &self.source,
                "html",
                Some(460.0),
                self.state,
                &p,
            )
        } else if let Err(reason) = validation {
            v_flex()
                .w_full()
                .p(px(14.0))
                .gap(px(6.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.danger)
                        .child("Sandboxed HTML Preview Blocked"),
                )
                .child(div().text_xs().text_color(p.text_muted).child(reason))
                .into_any_element()
        } else if let Some(pane) = browser {
            div().w_full().h(px(460.0)).child(pane).into_any_element()
        } else {
            let doc_title = extract_html_title(&self.source).unwrap_or_else(|| self.title.clone());
            let snippet = extract_text_preview(&self.source);
            let (hs_launch, wb_launch, src_launch) = (hs.clone(), self.state, self.source);
            v_flex()
                .w_full()
                .p(px(16.0))
                .gap(px(10.0))
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            Icon::new(IconName::Globe)
                                .size(px(15.0))
                                .text_color(p.accent_text),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(doc_title),
                        ),
                )
                .when(!snippet.is_empty(), |d| {
                    d.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(7.0))
                            .bg(p.subcard)
                            .border_1()
                            .border_color(p.hairline)
                            .text_xs()
                            .text_color(p.text_secondary)
                            .child(snippet),
                    )
                })
                .when_some(live_error, |d, err| {
                    d.child(div().text_xs().text_color(p.danger).child(err))
                })
                .child(
                    h_flex()
                        .gap(px(8.0))
                        .items_center()
                        .child(
                            Button::new(SharedString::from(format!("{id}-html-launch")))
                                .small()
                                .primary()
                                .label("Launch Sandboxed Live Preview")
                                .on_click(move |_, window, cx| {
                                    let doc = inject_sandbox_csp(&src_launch);
                                    match EphemeralHtmlServer::start(doc) {
                                        Ok(srv) => {
                                            let url = srv.url.clone();
                                            let token = srv.auth_token.clone();
                                            let bp = cx.new(|cx| {
                                                BrowserPane::new_artifact_sandbox(
                                                    wb_launch.clone(),
                                                    url.clone(),
                                                    token,
                                                    window,
                                                    cx,
                                                )
                                            });
                                            bp.update(cx, |b, cx| b.load_url(url, window, cx));
                                            hs_launch.update(cx, |s, cx| {
                                                s.server = Some(srv);
                                                s.browser = Some(bp);
                                                s.live_error = None;
                                                cx.notify();
                                            });
                                        }
                                        Err(err) => hs_launch.update(cx, |s, cx| {
                                            s.live_error = Some(err);
                                            cx.notify();
                                        }),
                                    }
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_dim)
                                .child("Zero idle RAM · Strict CSP sandbox · No autofill or outbound navigation"),
                        ),
                )
                .into_any_element()
        };

        v_flex()
            .w_full()
            .rounded(px(10.0))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(header)
            .child(body)
    }
}

fn html_mode_pill(
    id: String,
    label: &'static str,
    active: bool,
    target: HtmlMode,
    hs: Entity<HtmlViewerState>,
    p: SagePalette,
) -> AnyElement {
    h_flex()
        .id(SharedString::from(id))
        .h(px(20.0))
        .px(px(7.0))
        .items_center()
        .rounded(px(4.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(if active { p.text_primary } else { p.text_muted })
        .when(active, |d| {
            d.bg(p.row_selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_click(move |_, _, cx| {
            hs.update(cx, |s, cx| {
                s.mode = target;
                if target == HtmlMode::Source {
                    s.stop_live();
                }
                cx.notify();
            });
        })
        .child(label)
        .into_any_element()
}

/// Renders a lazy zero-idle-RAM sandboxed HTML artifact viewer (`Preview | Source`).
pub fn render_html_viewer(
    id: impl Into<String>,
    title: impl Into<String>,
    source: &str,
    state: Entity<WorkbenchState>,
    p: &SagePalette,
) -> AnyElement {
    ViewElement::new(HtmlViewerView {
        id: id.into(),
        title: title.into(),
        source: source.to_owned(),
        state,
        palette: *p,
    })
    .into_any_element()
}
