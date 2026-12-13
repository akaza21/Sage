//! Claude/ChatGPT-style floating/docked Annotation Composer with quoted highlight preview,
//! `Enter` to save / `Esc` to cancel, and integrated live Voice Dictation (`VoiceTarget::Annotation`).

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Task, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, IconName, Sizable as _, h_flex, v_flex};

pub use super::voice_strip::render_annotation_voice_strip;
use super::voice_strip::voice_pill_button;
use super::{TextSelectionAnchor, truncate_quote_preview};
use crate::state::{WorkbenchState, append_voice_transcript};

type SaveAnnotationFn = Rc<dyn Fn(TextSelectionAnchor, String, &mut Window, &mut App)>;
type CancelAnnotationFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callbacks wired by the host pane (Artifact Preview or Chat Transcript).
pub struct AnnotationComposerCallbacks {
    pub on_save: SaveAnnotationFn,
    pub on_cancel: CancelAnnotationFn,
}

/// Reusable GPUI Annotation Composer entity with integrated offline voice dictation.
pub struct AnnotationComposerView {
    state: Entity<WorkbenchState>,
    voice_target_id: String,
    anchor: TextSelectionAnchor,
    input: Entity<InputState>,
    focus_handle: FocusHandle,
    callbacks: AnnotationComposerCallbacks,
    voice_meter_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AnnotationComposerView {
    pub fn new(
        state: Entity<WorkbenchState>,
        voice_target_id: String,
        anchor: TextSelectionAnchor,
        callbacks: AnnotationComposerCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Add a comment or instruction..."));
        input.update(cx, |inp, cx| inp.focus(window, cx));
        let focus_handle = cx.focus_handle();

        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_voice_meter_timer(cx);
            cx.notify();
        });
        let input_sub =
            cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, win, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(win, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            );

        Self {
            state,
            voice_target_id,
            anchor,
            input,
            focus_handle,
            callbacks,
            voice_meter_task: None,
            _subscriptions: vec![state_sub, input_sub],
        }
    }

    pub fn anchor(&self) -> &TextSelectionAnchor {
        &self.anchor
    }

    pub fn voice_target_id(&self) -> &str {
        &self.voice_target_id
    }

    pub fn draft_text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drain_pending_voice_insert(window, cx);
        let snap = self
            .state
            .read(cx)
            .annotation_voice_snapshot(Some(&self.voice_target_id));
        if snap.active {
            self.state
                .update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
        }
        let body = self.input.read(cx).value().trim().to_owned();
        if body.is_empty() {
            return;
        }
        let (anchor, on_save) = (self.anchor.clone(), Rc::clone(&self.callbacks.on_save));
        self.input
            .update(cx, |inp, cx| inp.set_value("", window, cx));
        (on_save)(anchor, body, window, cx);
    }

    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self
            .state
            .read(cx)
            .annotation_voice_snapshot(Some(&self.voice_target_id))
            .active;
        if active {
            self.state
                .update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
        }
        self.voice_meter_task = None;
        let on_cancel = Rc::clone(&self.callbacks.on_cancel);
        (on_cancel)(window, cx);
    }

    fn drain_pending_voice_insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pending = self.state.update(cx, |s, _| {
            s.take_annotation_voice_insert(&self.voice_target_id)
        });
        if let Some(spoken) = pending {
            let cur = self.input.read(cx).value().to_string();
            let next = append_voice_transcript(&cur, &spoken);
            self.input
                .update(cx, |inp, cx| inp.set_value(next, window, cx));
        }
    }

    fn sync_voice_meter_timer(&mut self, cx: &mut Context<Self>) {
        let active = self
            .state
            .read(cx)
            .annotation_voice_snapshot(Some(&self.voice_target_id))
            .active;
        if !active {
            self.voice_meter_task = None;
            return;
        }
        if self.voice_meter_task.is_some() {
            return;
        }
        let target_id = self.voice_target_id.clone();
        self.voice_meter_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                let keep = this
                    .update(cx, |view, cx| {
                        let on = view
                            .state
                            .read(cx)
                            .annotation_voice_snapshot(Some(&target_id))
                            .active;
                        if on {
                            cx.notify();
                        } else {
                            view.voice_meter_task = None;
                        }
                        on
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        }));
    }
}

impl Render for AnnotationComposerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_voice_insert(window, cx);
        self.sync_voice_meter_timer(cx);

        let (p, snap) = {
            let s = self.state.read(cx);
            (
                s.palette(),
                s.annotation_voice_snapshot(Some(&self.voice_target_id)),
            )
        };
        let has_draft = !self.input.read(cx).value().trim().is_empty();
        let quote_preview = truncate_quote_preview(&self.anchor.quote, 140);
        let anchor_label = self.anchor.anchor_label.trim().to_owned();
        let tid = self.voice_target_id.clone();
        let mic_state = self.state.clone();
        let dictating = snap.active;

        let quote_header = v_flex()
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .gap(px(3.0))
            .rounded(px(8.0))
            .bg(p.subcard)
            .border_l_2()
            .border_color(p.accent)
            .when(!anchor_label.is_empty(), |col| {
                col.child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.accent_text)
                        .child(anchor_label),
                )
            })
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .max_h(px(34.0))
                    .overflow_hidden()
                    .whitespace_normal()
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(p.text_secondary)
                    .child(format!("“{quote_preview}”")),
            );

        let (mic_bg, mic_fg, mic_lbl) = if dictating {
            (p.accent_surface, p.accent_text, "Listening")
        } else {
            (p.fill_soft, p.text_secondary, "Dictate")
        };
        let mic_btn = voice_pill_button(
            format!("ann-comp-mic-{tid}"),
            26.0,
            mic_bg,
            mic_fg,
            Some((IconName::Mic, 12.5, mic_fg)),
            mic_lbl,
            move |_, _, cx| {
                cx.stop_propagation();
                let id = tid.clone();
                mic_state.update(cx, |s, cx| s.start_annotation_voice_dictation(id, cx));
            },
        );

        let voice_strip = dictating
            .then(|| render_annotation_voice_strip(&self.voice_target_id, &snap, &self.state, &p));

        v_flex()
            .id(SharedString::from(format!(
                "ann-composer-{}",
                self.voice_target_id
            )))
            .track_focus(&self.focus_handle)
            .w_full()
            .max_w(px(380.0))
            .p(px(10.0))
            .gap(px(8.0))
            .rounded(px(12.0))
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .shadow_lg()
            .occlude()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, win, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    cx.stop_propagation();
                    this.cancel(win, cx);
                }
            }))
            .child(quote_header)
            .child(
                div()
                    .w_full()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(8.0))
                    .bg(p.composer)
                    .border_1()
                    .border_color(p.hairline)
                    .child(Input::new(&self.input).small().appearance(false)),
            )
            .when_some(voice_strip, |col, strip| col.child(strip))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(mic_btn)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                Button::new("ann-comp-cancel")
                                    .xsmall()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(cx.listener(|this, _, win, cx| this.cancel(win, cx))),
                            )
                            .child(
                                Button::new("ann-comp-save")
                                    .xsmall()
                                    .primary()
                                    .disabled(!has_draft)
                                    .label("Save comment")
                                    .on_click(cx.listener(|this, _, win, cx| this.submit(win, cx))),
                            ),
                    ),
            )
    }
}
