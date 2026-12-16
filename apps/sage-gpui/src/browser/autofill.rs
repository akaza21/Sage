//! Zero-exposure exact-origin Autofill popover and CDP injection flow for `BrowserPane`.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    Icon, IconName, Sizable as _, StyledExt as _, h_flex, scroll::ScrollableElement as _, v_flex,
};
use tokio::sync::oneshot;

use super::BrowserPane;
use super::worker::WorkerCommand;
use crate::popover::{popover_surface, render_anchored_popover};
use crate::runtime::{OriginCredential, exact_autofill_origin};
use crate::theme::SagePalette;

impl BrowserPane {
    fn current_autofill_origin(&self) -> Option<String> {
        self.current_url
            .as_deref()
            .and_then(exact_autofill_origin)
            .map(|(o, _)| o)
    }

    pub(super) fn clear_autofill_state(&mut self) {
        (
            self.autofill_open,
            self.autofill_loading,
            self.autofill_has_saved,
        ) = (false, false, false);
        self.autofill_delay.reset();
        self.autofill_items.clear();
        (self.autofill_error, self.autofill_url, self.autofill_task) = (None, None, None);
        (self.autofill_probe_origin, self.autofill_probe_task) = (None, None);
    }

    /// Probes off-thread whether a saved login exists for the active origin so the key icon only
    /// renders when relevant (`T1`/`T9`, `P2-4`).
    pub(super) fn probe_autofill_for_current_origin(&mut self, cx: &mut Context<Self>) {
        let Some(origin) = (!self.mode.is_artifact_sandbox() && self.is_live())
            .then(|| self.current_autofill_origin())
            .flatten()
        else {
            (
                self.autofill_has_saved,
                self.autofill_probe_origin,
                self.autofill_probe_task,
            ) = (false, None, None);
            return;
        };
        let runtime = self.state.read(cx).runtime.clone();
        let probe_key = format!("{origin}\x1f{}", runtime.passwords().revision());
        if self.autofill_probe_origin.as_deref() == Some(probe_key.as_str()) {
            return;
        }
        self.autofill_probe_origin = Some(probe_key.clone());
        self.autofill_has_saved = false;
        let probe_origin = origin;
        self.autofill_probe_task = Some(cx.spawn(async move |this, cx| {
            // P2-4: probe ONLY the local saved-logins vault; external vault CLIs run only on click.
            let has = cx
                .background_executor()
                .spawn(async move {
                    runtime.passwords().supported()
                        && matches!(
                            runtime.passwords().overview(&probe_origin),
                            Ok(sage_browser::PasswordsOverview::Ready(page))
                                if page.entries.iter().any(|e| e.origin == probe_origin)
                        )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.autofill_probe_origin.as_deref() == Some(probe_key.as_str()) {
                    this.autofill_has_saved = has;
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn toggle_autofill_popover(
        &mut self,
        window: &gpui::Window,
        cx: &mut Context<Self>,
    ) {
        if self.mode.is_artifact_sandbox() {
            self.clear_autofill_state();
            return;
        }
        self.menu_open = false;
        if !crate::popover::PopoverDismissRegistry::should_open_on_toggle(
            "browser-autofill",
            self.autofill_open,
            window,
            cx,
        ) {
            self.clear_autofill_state();
            cx.notify();
            return;
        }
        let Some(url) = self.current_url.clone() else {
            return;
        };
        if !self.is_live() || exact_autofill_origin(&url).is_none() {
            return;
        }
        let runtime = self.state.read(cx).runtime.clone();
        self.autofill_open = true;
        self.autofill_loading = true;
        self.autofill_error = None;
        self.autofill_items.clear();
        self.autofill_url = Some(url.clone());
        self.autofill_delay
            .start(cx, |pane| &mut pane.autofill_delay);
        cx.notify();

        self.autofill_task = Some(cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { runtime.list_credentials_for_origin(&url) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.autofill_loading = false;
                this.autofill_task = None;
                this.autofill_delay.reset();
                match res {
                    Ok(items) => {
                        this.autofill_items = items;
                        this.autofill_error = None;
                    }
                    Err(err) => {
                        this.autofill_items.clear();
                        this.autofill_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn trigger_autofill(&mut self, cred: OriginCredential, cx: &mut Context<Self>) {
        if self.mode.is_artifact_sandbox() {
            self.clear_autofill_state();
            return;
        }
        self.autofill_open = false;
        self.autofill_loading = false;
        cx.notify();
        let runtime = self.state.read(cx).runtime.clone();
        let expected_origin = cred.origin.clone();

        self.autofill_task = Some(cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_executor()
                .spawn(async move { runtime.resolve_secret_for_autofill(&cred) })
                .await;
            let (username, password) = match resolved {
                Ok(pair) => pair,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| {
                        this.autofill_task = None;
                        this.toast(err, true, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let display_user = if username.is_empty() {
                expected_origin.clone()
            } else {
                username.clone()
            };
            let (tx, rx) = oneshot::channel();
            let submitted = this.update(cx, |this, cx| {
                if this.current_autofill_origin().as_deref() != Some(expected_origin.as_str()) {
                    this.autofill_task = None;
                    this.toast("Page origin changed; autofill cancelled.", true, cx);
                    return false;
                }
                let Some(worker) = &this.worker else {
                    this.autofill_task = None;
                    this.toast("Live browser engine is not running.", true, cx);
                    return false;
                };
                worker.submit_command(
                    this.nav_seq,
                    WorkerCommand::Autofill {
                        expected_origin,
                        username,
                        password,
                        reply: tx,
                    },
                );
                true
            });
            if !matches!(submitted, Ok(true)) {
                return;
            }
            let outcome = rx.await;
            let _ = this.update(cx, |this, cx| {
                this.autofill_task = None;
                match outcome {
                    Ok(Ok(res)) if res.filled_password => {
                        let msg = if res.filled_username {
                            format!("Autofilled login for {display_user}")
                        } else {
                            format!("Autofilled password for {display_user}")
                        };
                        this.toast(msg, false, cx);
                    }
                    Ok(Ok(_)) => {
                        this.toast("No visible password input found on this page.", true, cx)
                    }
                    Ok(Err(err)) => this.toast(err, true, cx),
                    Err(_) => this.toast("Autofill was interrupted before completing.", true, cx),
                }
                cx.notify();
            });
        }));
    }
}

pub(super) fn render_autofill_popover(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let origin_label = pane
        .current_autofill_origin()
        .unwrap_or_else(|| "Unsupported origin".to_owned());

    let card = popover_surface(&p)
        .w(px(284.0))
        .p(px(8.0))
        .gap(px(6.0))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_medium()
                                .text_color(p.text_primary)
                                .child("Autofill"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .truncate()
                                .child(origin_label),
                        ),
                )
                .child(
                    div()
                        .id("browser-autofill-close")
                        .size(px(22.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|h| h.bg(p.row_hover))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.clear_autofill_state();
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Close).xsmall().text_color(p.text_muted)),
                ),
        )
        .child(div().h(px(1.0)).w_full().bg(p.hairline))
        .when(pane.autofill_loading, |el| {
            let label = pane
                .autofill_delay
                .label("Checking saved accounts…", "Still checking saved accounts…");
            el.when_some(label, |el, txt| {
                el.child(
                    h_flex()
                        .py(px(10.0))
                        .gap(px(6.0))
                        .items_center()
                        .child(crate::loading::render_spinner(
                            "browser-autofill-spin",
                            crate::loading::SpinnerSize::Xs,
                            p.text_muted,
                            pane.visible,
                        ))
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(txt),
                        ),
                )
            })
        })
        .when_some(pane.autofill_error.clone(), |el, err| {
            el.child(
                h_flex()
                    .py(px(6.0))
                    .gap(px(6.0))
                    .items_start()
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .xsmall()
                            .text_color(p.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(p.text_secondary)
                            .child(err),
                    ),
            )
        })
        .when(
            !pane.autofill_loading
                && pane.autofill_error.is_none()
                && pane.autofill_items.is_empty(),
            |el| {
                el.child(
                    div()
                        .py(px(8.0))
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("No saved accounts match this exact origin."),
                )
            },
        )
        .when(!pane.autofill_items.is_empty(), |el| {
            el.child(
                v_flex()
                    .max_h(px(220.0))
                    .gap(px(2.0))
                    .overflow_y_scrollbar()
                    .children(pane.autofill_items.iter().enumerate().map(|(idx, cred)| {
                        let clicked = cred.clone();
                        let label = if cred.username.is_empty() {
                            "(no username)".to_owned()
                        } else {
                            cred.username.clone()
                        };
                        h_flex()
                            .id(SharedString::from(format!("browser-autofill-item-{idx}")))
                            .h(px(32.0))
                            .px(px(8.0))
                            .gap(px(8.0))
                            .items_center()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(p.row_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_autofill(clicked.clone(), cx)
                            }))
                            .child(
                                Icon::new(IconName::User)
                                    .xsmall()
                                    .text_color(p.text_secondary),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.0))
                                    .text_color(p.text_primary)
                                    .truncate()
                                    .child(label),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .bg(p.row_selected)
                                    .text_size(px(10.5))
                                    .text_color(p.text_muted)
                                    .flex_shrink_0()
                                    .child(cred.source.badge()),
                            )
                    })),
            )
        })
        .into_any_element();
    let dismiss_ent = cx.entity();
    let anchor = div().absolute().top(px(44.0)).right(px(36.0));
    render_anchored_popover(
        "browser-autofill",
        anchor,
        card,
        move |cx| {
            dismiss_ent.update(cx, |this, cx| {
                if this.autofill_open {
                    this.clear_autofill_state();
                    cx.notify();
                    true
                } else {
                    false
                }
            })
        },
        cx,
    )
}
