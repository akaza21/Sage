use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;

use super::popover::place_over_text;
use super::{SelectionSource, TextSelectionAnchor};
use crate::agent::composer::{
    dictated_words, redraw_while_dictating, render_scrolling_waveform, round_button,
    split_voice_display_segments, voice_active_word_color,
};
use sage_gpui_core::state::{AnnotationVoiceSnapshot, WorkbenchState, append_voice_transcript};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{Labeled as _, tinted_icon, words};

const MAX_WIDTH: f32 = 336.0;
const HEIGHT: f32 = 104.0;

type SaveAnnotationFn = Rc<dyn Fn(TextSelectionAnchor, String, &mut Window, &mut App) -> bool>;
type CancelAnnotationFn = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct AnnotationComposerCallbacks {
    pub on_save: SaveAnnotationFn,
    pub on_cancel: CancelAnnotationFn,
    pub on_delete: Option<CancelAnnotationFn>,
}

pub struct AnnotationComposerView {
    state: Entity<WorkbenchState>,
    voice_target: String,
    anchor: TextSelectionAnchor,
    save_error: Option<&'static str>,
    input: Entity<InputState>,
    focus: FocusHandle,
    callbacks: AnnotationComposerCallbacks,
    voice_redraw: Option<Task<()>>,
    was_dictated: bool,
    _subscriptions: [Subscription; 2],
}

pub fn comment_card(
    id: impl Into<SharedString>,
    card: Entity<AnnotationComposerView>,
    at: (f32, f32),
    viewport: (f32, f32),
) -> Stateful<Div> {
    let width = MAX_WIDTH.min((viewport.0 - 16.0).max(160.0));
    let pos = place_over_text(at, (width, HEIGHT), viewport);
    div()
        .id(id.into())
        .absolute()
        .left(px(pos.left))
        .top(px(pos.top))
        .w(px(width))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(card)
}

impl AnnotationComposerView {
    pub fn new(
        state: Entity<WorkbenchState>,
        voice_target: String,
        anchor: TextSelectionAnchor,
        comment: Option<String>,
        callbacks: AnnotationComposerCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = match anchor.source {
            SelectionSource::ChatTranscript => "Add an optional comment…",
            SelectionSource::ArtifactPreview => "Add a comment…",
        };
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(placeholder);
            if let Some(comment) = comment {
                input.set_value(comment, window, cx);
            }
            input.focus(window, cx);
            input
        });
        let voice = cx.observe_in(&state, window, |this, _, window, cx| {
            this.take_dictated_words(window, cx);
            this.was_dictated |= this.is_dictating(cx);
            this.sync_voice_redraw(cx);
            cx.notify();
        });
        let typing = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            InputEvent::Change => {
                this.save_error = None;
                cx.notify();
            }
            _ => {}
        });
        Self {
            state,
            voice_target,
            anchor,
            save_error: None,
            input,
            focus: cx.focus_handle(),
            callbacks,
            voice_redraw: None,
            was_dictated: false,
            _subscriptions: [voice, typing],
        }
    }

    pub fn anchor(&self) -> &TextSelectionAnchor {
        &self.anchor
    }

    pub fn save_error(&self) -> Option<&'static str> {
        self.save_error
    }

    pub fn draft_text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn is_unused(&self, cx: &App) -> bool {
        !self.was_dictated && self.input.read(cx).value().trim().is_empty()
    }

    fn can_save(&self, cx: &App) -> bool {
        self.anchor.source == SelectionSource::ChatTranscript
            || !self.input.read(cx).value().trim().is_empty()
    }

    fn is_dictating(&self, cx: &App) -> bool {
        let target = self
            .state
            .read(cx)
            .annotation_voice
            .active_target_id
            .as_ref();
        target == Some(&self.voice_target)
    }

    fn sync_voice_redraw(&mut self, cx: &mut Context<Self>) {
        let dictating = self.is_dictating(cx);
        redraw_while_dictating(&mut self.voice_redraw, dictating, Self::is_dictating, cx);
    }

    pub fn stop_dictation(&mut self, cx: &mut Context<Self>) {
        if self.is_dictating(cx) {
            self.state
                .update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
        }
    }

    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.take_dictated_words(window, cx);
        self.stop_dictation(cx);
        if !self.can_save(cx) {
            return;
        }
        let comment = self.input.read(cx).value().trim().to_owned();
        let on_save = Rc::clone(&self.callbacks.on_save);
        if on_save(self.anchor.clone(), comment, window, cx) {
            self.save_error = None;
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        } else {
            self.save_error = Some("Maximum 8 citations reached");
            cx.notify();
        }
    }

    fn cancel_dictation(&mut self, cx: &mut Context<Self>) {
        if self.is_dictating(cx) {
            self.state
                .update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
        }
        self.voice_redraw = None;
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_dictation(cx);
        Rc::clone(&self.callbacks.on_cancel)(window, cx);
    }

    pub fn delete_or_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_dictation(cx);
        let AnnotationComposerCallbacks {
            on_delete,
            on_cancel,
            ..
        } = &self.callbacks;
        Rc::clone(on_delete.as_ref().unwrap_or(on_cancel))(window, cx);
    }

    fn take_dictated_words(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = &self.voice_target;
        let spoken = self
            .state
            .update(cx, |s, _| s.take_annotation_voice_insert(target));
        if let Some(spoken) = spoken {
            self.input.update(cx, |input, cx| {
                let text = append_voice_transcript(&input.value(), &spoken);
                input.set_value(text, window, cx);
            });
        }
    }

    fn render_buttons(&self, dictating: bool, p: &SagePalette, cx: &Context<Self>) -> Div {
        let (hover, target) = (p.row_hover, &self.voice_target);
        let discard = if self.callbacks.on_delete.is_some() {
            "Delete citation"
        } else {
            "Discard comment"
        };
        let (mic_color, mic_hover) = if dictating {
            (p.accent_text, p.accent_surface)
        } else {
            (p.text_secondary, hover)
        };
        let (save_bg, save_fg) = (p.text_primary, p.card);
        let pill = |id: &'static str, label| {
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .h(px(28.0))
                .rounded_full()
                .text_size(ui_px(12.0))
                .labeled(label)
                .child(label)
        };
        h_flex()
            .w_full()
            .justify_between()
            .gap(px(8.0))
            .child(
                round_button(format!("ann-comp-trash-{target}"), 28.0, discard)
                    .debug_selector(|| "ann-comp-trash".into())
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        this.delete_or_discard(window, cx);
                    }))
                    .child(tinted_icon(AssetIcon::Trash, 14.0, p.text_muted)),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .child(
                        round_button(format!("ann-comp-mic-{target}"), 28.0, "Dictate comment")
                            .debug_selector(|| "ann-comp-mic".into())
                            .when(dictating, |mic| mic.bg(p.accent_surface))
                            .cursor_pointer()
                            .hover(move |s| s.bg(mic_hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                let target = this.voice_target.clone();
                                this.state.update(cx, |s, cx| {
                                    s.start_annotation_voice_dictation(target, cx);
                                });
                            }))
                            .child(tinted_icon(IconName::Mic, 14.0, mic_color)),
                    )
                    .child(
                        pill("ann-comp-cancel", "Cancel")
                            .px(px(12.0))
                            .border_1()
                            .border_color(p.hairline_strong)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(|this, _, window, cx| {
                                cx.stop_propagation();
                                this.cancel(window, cx);
                            })),
                    )
                    .child(
                        pill("ann-comp-save", "Save")
                            .px(px(14.0))
                            .bg(save_bg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(save_fg)
                            .map(|save| {
                                if !self.can_save(cx) {
                                    return save.opacity(0.4);
                                }
                                save.cursor_pointer().hover(|s| s.opacity(0.9)).on_click(
                                    cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.submit(window, cx);
                                    }),
                                )
                            }),
                    ),
            )
    }

    fn render_dictation(&self, voice: &AnnotationVoiceSnapshot, p: &SagePalette) -> Stateful<Div> {
        let (target, selected, active) = (&self.voice_target, p.row_selected, p.fill_active);
        let spoken = split_voice_display_segments(
            "",
            &voice.stable_interim_text,
            &voice.unstable_tail_text,
            &voice.interim_text,
        );
        let has_words = !spoken.0.is_empty() || !spoken.1.is_empty();
        let shows_caret = voice.speaking || (voice.elapsed_ms / 530).is_multiple_of(2);
        let caret = if shows_caret { 0.88 } else { 0.16 };
        let done_border = if voice.speaking {
            voice_active_word_color(p).opacity(0.6)
        } else {
            p.hairline_strong
        };
        let (cancelled, done) = (self.state.clone(), self.state.clone());
        v_flex()
            .id(SharedString::from(format!("ann-voice-strip-{target}")))
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .gap(px(6.0))
            .rounded(px(10.0))
            .bg(p.composer)
            .border_1()
            .border_color(p.hairline_strong)
            .when(has_words, |strip| {
                strip.child(
                    words(12.0, p.text_primary, dictated_words(spoken, caret, p))
                        .w_full()
                        .px(px(2.0))
                        .line_height(ui_px(17.0)),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .child(
                        round_button(
                            format!("ann-voice-cancel-{target}"),
                            26.0,
                            "Cancel dictation",
                        )
                        .bg(p.row_hover)
                        .border_1()
                        .border_color(p.hairline_strong)
                        .cursor_pointer()
                        .hover(move |s| s.bg(selected))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cancelled.update(cx, |s, cx| s.cancel_annotation_voice_dictation(cx));
                        })
                        .child(tinted_icon(
                            IconName::Close,
                            12.0,
                            p.text_primary,
                        )),
                    )
                    .child(render_scrolling_waveform(&voice.waveform_samples, 18.0, p))
                    .child(
                        round_button(format!("ann-voice-done-{target}"), 26.0, "Stop & keep text")
                            .bg(selected)
                            .border_1()
                            .border_color(done_border)
                            .cursor_pointer()
                            .hover(move |s| s.bg(active))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                done.update(cx, |s, cx| s.stop_annotation_voice_dictation(cx));
                            })
                            .child(div().size(px(8.5)).rounded(px(2.0)).bg(p.text_primary)),
                    ),
            )
    }
}

impl Render for AnnotationComposerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_voice_redraw(cx);
        let s = self.state.read(cx);
        let (p, voice) = (
            s.palette(),
            s.annotation_voice_snapshot(Some(&self.voice_target)),
        );
        v_flex()
            .id(SharedString::from(format!(
                "ann-composer-{}",
                self.voice_target
            )))
            .debug_selector(|| "ann-comment-popover".into())
            .track_focus(&self.focus)
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .gap(px(8.0))
            .rounded(px(14.0))
            .bg(p.popover)
            .border_1()
            .border_color(p.hairline_strong)
            .shadow_lg()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(window, cx);
                }
            }))
            .child(Input::new(&self.input).small().appearance(false))
            .children(voice.active.then(|| self.render_dictation(&voice, &p)))
            .children(self.save_error.map(|error| words(11.0, p.danger, error)))
            .child(self.render_buttons(voice.active, &p, cx))
    }
}
