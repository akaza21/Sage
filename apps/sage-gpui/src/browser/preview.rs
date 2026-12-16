//! Live GPU PNG preview surface (click, scroll, DOM Annotate), idle, and loading renderers.

use std::ops::Range;

use gpui::{
    AnyElement, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler,
    ImageSource, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ObjectFit, ParentElement, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Size, Styled,
    StyledImage as _, UTF16Selection, Window, canvas, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, scroll::ScrollableElement as _, v_flex,
};

use crate::theme::SagePalette;

use super::preview_fallback::render_fallback;
use super::{BrowserPane, EngineSurface, LiveFrame};

pub(super) fn render_preview_surface(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let mono = cx.theme().mono_font_family.clone();
    let content = match &pane.surface {
        EngineSurface::Idle => super::ntp::render_ntp(pane, p, cx),
        EngineSurface::Loading { url, message } => render_loading(url, message, p, &mono),
        EngineSurface::Live(frame) => render_live_frame(pane, frame, p, cx),
        EngineSurface::Fallback { state, engine_note } => {
            render_fallback(pane, state, engine_note.as_deref(), p, &mono, cx)
        }
    };

    if let Some(max_w) = pane.viewport.max_width_px(pane.rotated) {
        let emulated = v_flex()
            .w_full()
            .max_w(px(max_w))
            .mx_auto()
            .when(matches!(pane.surface, EngineSurface::Live(_)), |el| {
                el.flex_1().min_h(px(320.0))
            })
            .rounded(px(10.0))
            .bg(p.subcard)
            .border_1()
            .border_color(if pane.annotate_active {
                p.accent
            } else {
                p.hairline
            })
            .overflow_hidden()
            .child(content);
        return v_flex()
            .id("browser-preview-scroll")
            .flex_1()
            .min_h_0()
            .p_3()
            .overflow_y_scrollbar()
            .child(emulated)
            .into_any_element();
    }

    let surface_bounds = pane.surface_bounds.clone();
    let base = v_flex()
        .id("browser-preview-scroll")
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .bg(p.window)
        .when(pane.annotate_active, |el| {
            el.border_t_1().border_color(p.accent)
        })
        .child(crate::popover::bounds_tracker(surface_bounds));
    if matches!(pane.surface, EngineSurface::Live(_)) {
        base.child(content).into_any_element()
    } else {
        base.overflow_y_scrollbar()
            .child(content)
            .into_any_element()
    }
}

fn render_live_frame(
    pane: &BrowserPane,
    frame: &LiveFrame,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let bounds_cell = pane.frame_bounds.clone();
    let preview_focus = pane.preview_focus.clone();
    let entity = cx.entity();
    let (vw, vh) = (frame.viewport_width, frame.viewport_height);
    let annotate = pane.annotate_active;
    let status_note = pane.last_inspected.clone().or_else(|| {
        annotate
            .then(|| "Annotate active — click any element to send DOM context to chat".to_owned())
    });

    v_flex()
        .flex_1()
        .min_h(px(280.0))
        .w_full()
        .child(
            div()
                .id("browser-live-frame")
                .debug_selector(|| "browser-live-frame".into())
                .track_focus(&pane.preview_focus)
                .key_context(super::keys::BROWSER_PAGE_KEY_CONTEXT)
                .relative()
                .flex_1()
                .min_h(px(260.0))
                .w_full()
                .bg(p.window)
                .overflow_hidden()
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.menu_open = false;
                        this.last_click_pos = Some(ev.position);
                        window.focus(&this.preview_focus, cx);
                        if let Some(bounds) = this.frame_bounds.get()
                            && let Some((x, y)) = map_point_to_viewport(ev.position, bounds, vw, vh)
                        {
                            if this.annotate_active {
                                this.dispatch_inspect(x, y, cx);
                            } else if ev.modifiers.control || ev.modifiers.platform {
                                this.dispatch_open_link_at(x, y, cx);
                            } else {
                                this.dispatch_click(x, y, cx);
                            }
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.menu_open = false;
                        window.focus(&this.preview_focus, cx);
                        if let Some(bounds) = this.frame_bounds.get()
                            && let Some((x, y)) = map_point_to_viewport(ev.position, bounds, vw, vh)
                        {
                            this.dispatch_open_link_at(x, y, cx);
                        }
                    }),
                )
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    let mods = ev.keystroke.modifiers;
                    let is_control_nav = matches!(
                        ev.keystroke.key.as_str(),
                        "enter"
                            | "backspace"
                            | "tab"
                            | "escape"
                            | "delete"
                            | "left"
                            | "right"
                            | "up"
                            | "down"
                            | "home"
                            | "end"
                            | "pageup"
                            | "pagedown"
                    );
                    if !is_control_nav
                        && (ev.prefer_character_input || ev.keystroke.key.is_empty())
                        && !mods.control
                        && !mods.alt
                        && !mods.platform
                    {
                        return;
                    }
                    if this.dispatch_key(ev, cx) {
                        cx.stop_propagation();
                    }
                }))
                .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                    let (dx, dy) = match ev.delta {
                        ScrollDelta::Lines(pt) => {
                            (f64::from(-pt.x * 60.0), f64::from(-pt.y * 60.0))
                        }
                        ScrollDelta::Pixels(pt) => {
                            (f64::from(-f32::from(pt.x)), f64::from(-f32::from(pt.y)))
                        }
                    };
                    if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
                        let (x, y) = this
                            .frame_bounds
                            .get()
                            .and_then(|b| map_point_to_viewport(ev.position, b, vw, vh))
                            .unwrap_or((f64::from(vw) * 0.5, f64::from(vh) * 0.5));
                        this.dispatch_scroll(x, y, dx, dy, cx);
                    }
                }))
                .child(
                    canvas(
                        move |bounds, _, _| bounds_cell.set(Some(bounds)),
                        move |bounds, _, window, cx| {
                            window.handle_input(
                                &preview_focus,
                                ElementInputHandler::new(bounds, entity.clone()),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    img(ImageSource::Render(frame.image.clone()))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .when_some(pane.ime_marked_text.clone(), |el, marked| {
                    el.child(
                        div()
                            .debug_selector(|| "browser-ime-composition".into())
                            .absolute()
                            .bottom(px(8.0))
                            .left(px(8.0))
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(p.popover)
                            .border_1()
                            .border_color(p.accent)
                            .text_xs()
                            .text_color(p.text_primary)
                            .child(marked),
                    )
                }),
        )
        .when_some(status_note, |el, note| {
            el.child(
                h_flex()
                    .px_3()
                    .py(px(5.0))
                    .gap(px(6.0))
                    .items_center()
                    .bg(if annotate { p.accent_surface } else { p.card })
                    .border_t_1()
                    .border_color(p.hairline)
                    .child(
                        Icon::new(IconName::Inspector)
                            .size(px(12.0))
                            .text_color(p.accent),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(if annotate {
                                p.accent_text
                            } else {
                                p.text_secondary
                            })
                            .truncate()
                            .child(note),
                    ),
            )
        })
        .into_any_element()
}

fn map_point_to_viewport(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    vw: u32,
    vh: u32,
) -> Option<(f64, f64)> {
    let bw = f32::from(bounds.size.width);
    let bh = f32::from(bounds.size.height);
    if bw <= 1.0 || bh <= 1.0 || vw == 0 || vh == 0 {
        return None;
    }
    let img_aspect = vw as f32 / vh as f32;
    let (draw_w, draw_h, off_x, off_y) = if (bw / bh) > img_aspect {
        let dw = bh * img_aspect;
        (dw, bh, (bw - dw) * 0.5, 0.0)
    } else {
        let dh = bw / img_aspect;
        (bw, dh, 0.0, (bh - dh) * 0.5)
    };
    let lx = f32::from(pos.x - bounds.origin.x) - off_x;
    let ly = f32::from(pos.y - bounds.origin.y) - off_y;
    if lx < 0.0 || lx > draw_w || ly < 0.0 || ly > draw_h {
        return None;
    }
    Some((
        f64::from(lx / draw_w) * f64::from(vw),
        f64::from(ly / draw_h) * f64::from(vh),
    ))
}

pub(super) fn render_loading(
    url: &str,
    msg: &str,
    p: SagePalette,
    mono: &SharedString,
) -> AnyElement {
    v_flex()
        .p_4()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Loader).small().text_color(p.accent))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_primary)
                        .child(msg.to_owned()),
                ),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(p.text_muted)
                .child(url.to_owned()),
        )
        .into_any_element()
}

impl EntityInputHandler for BrowserPane {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.is_live().then_some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.ime_marked_text
            .as_deref()
            .map(|t| 0..t.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.ime_marked_text.take().is_some() {
            cx.notify();
        }
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text().filter(|t| !t.is_empty()) {
            self.dispatch_text_input(&text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_text = None;
        if matches!(text, "" | "\r" | "\n" | "\t" | "\x08" | "\x1b" | "\x7f") {
            return;
        }
        tracing::debug!(len = text.len(), "browser preview replace_text_in_range");
        self.dispatch_text_input(text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_text = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let origin = self
            .last_click_pos
            .filter(|pt| element_bounds.contains(pt))
            .unwrap_or(element_bounds.origin);
        Some(Bounds::new(origin, Size::new(px(1.0), px(18.0))))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.is_live() && !self.menu_open && !self.autofill_open
    }
}
