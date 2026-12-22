//! Compact ChatGPT-parity floating comment popover above highlighted text with `Enter` to save,
//! `Esc` to cancel, ghost trash delete/discard, high-contrast `Save` pill, edit mode, and live
//! Voice Dictation (`VoiceTarget::Annotation`).

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Hsla, InteractiveElement as _, IntoElement,
    KeyDownEvent, MouseButton, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Task, Window, div, prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{IconName, Sizable as _, h_flex, v_flex};

pub use super::popover::{
    COMMENT_POPOVER_HEIGHT, COMMENT_POPOVER_MAX_WIDTH, clamp_comment_popover, comment_popover_width,
};
pub use super::voice_strip::render_annotation_voice_strip;
use super::voice_strip::{
    ComposerIconBtnSpec, ComposerPillBtnSpec, composer_icon_btn, composer_pill_btn,
};
use super::{SelectionSource, TextSelectionAnchor};
use crate::state::{WorkbenchState, append_voice_transcript};

type SaveAnnotationFn = Rc<dyn Fn(TextSelectionAnchor, String, &mut Window, &mut App) -> bool>;
type CancelAnnotationFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callbacks wired by the host pane (Artifact Preview or Chat Transcript).
pub struct AnnotationComposerCallbacks {
    pub on_save: SaveAnnotationFn,
    pub on_cancel: CancelAnnotationFn,
    pub on_delete: Option<CancelAnnotationFn>,
}

/// Edit seed passed when opening `AnnotationComposerView` for an existing citation.
pub struct AnnotationEditSeed {
    pub id: String,
    pub initial_comment: Option<String>,
}

/// Compact floating comment popover entity with optional edit mode and offline voice dictation.
pub struct AnnotationComposerView {
    state: Entity<WorkbenchState>,
    voice_target_id: String,
    anchor: TextSelectionAnchor,
    editing_id: Option<String>,
    allow_empty_comment: bool,
    save_error: Option<String>,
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
        Self::init(state, voice_target_id, anchor, None, callbacks, window, cx)
    }

    pub fn new_for_edit(
        state: Entity<WorkbenchState>,
        voice_target_id: String,
        anchor: TextSelectionAnchor,
        edit: AnnotationEditSeed,
        callbacks: AnnotationComposerCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::init(
            state,
            voice_target_id,
            anchor,
            Some(edit),
            callbacks,
            window,
            cx,
        )
    }

    fn init(
        state: Entity<WorkbenchState>,
        voice_target_id: String,
        anchor: TextSelectionAnchor,
        edit: Option<AnnotationEditSeed>,
        callbacks: AnnotationComposerCallbacks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (editing_id, initial_comment) = match edit {
            Some(seed) => (Some(seed.id), seed.initial_comment),
            None => (None, None),
        };
        let allow_empty_comment = anchor.source == SelectionSource::ChatTranscript;
        let placeholder = if allow_empty_comment {
            "Add an optional comment..."
        } else {
            "Add a comment..."
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        input.update(cx, |inp, cx| {
            if let Some(body) = initial_comment.filter(|s| !s.is_empty()) {
                inp.set_value(body, window, cx);
            }
            inp.focus(window, cx);
        });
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
                    InputEvent::Change => {
                        this.save_error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            );
        Self {
            state,
            voice_target_id,
            anchor,
            editing_id,
            allow_empty_comment,
            save_error: None,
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

    pub fn editing_id(&self) -> Option<&str> {
        self.editing_id.as_deref()
    }

    pub fn allow_empty_comment(&self) -> bool {
        self.allow_empty_comment
    }

    pub fn save_error(&self) -> Option<&str> {
        self.save_error.as_deref()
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
        if !self.allow_empty_comment && body.is_empty() {
            return;
        }
        let (anchor, on_save) = (self.anchor.clone(), Rc::clone(&self.callbacks.on_save));
        if (on_save)(anchor, body, window, cx) {
            self.save_error = None;
            self.input
                .update(cx, |inp, cx| inp.set_value("", window, cx));
        } else {
            self.save_error = Some("Maximum 8 citations reached".to_owned());
            cx.notify();
        }
    }

    fn cancel_active_voice(&mut self, cx: &mut Context<Self>) {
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
    }

    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_active_voice(cx);
        let on_cancel = Rc::clone(&self.callbacks.on_cancel);
        (on_cancel)(window, cx);
    }

    pub fn delete_or_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_active_voice(cx);
        if let Some(on_delete) = self.callbacks.on_delete.as_ref().map(Rc::clone) {
            (on_delete)(window, cx);
        } else {
            let on_cancel = Rc::clone(&self.callbacks.on_cancel);
            (on_cancel)(window, cx);
        }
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
        let can_save = self.allow_empty_comment || !self.input.read(cx).value().trim().is_empty();
        let tid = self.voice_target_id.clone();
        let mic_state = self.state.clone();
        let dictating = snap.active;
        let hover = p.row_hover;
        let trash_label = if self.editing_id.is_some() {
            "Delete citation"
        } else {
            "Discard comment"
        };
        let (save_bg, save_fg): (Hsla, Hsla) = if p.is_dark {
            (rgb(0xF4F4F5).into(), rgb(0x111113).into())
        } else {
            (rgb(0x18181B).into(), rgb(0xFFFFFF).into())
        };

        let trash_btn = composer_icon_btn(
            ComposerIconBtnSpec {
                id: format!("ann-comp-trash-{tid}"),
                dbg: "ann-comp-trash",
                icon: IconName::Delete,
                fg: p.text_muted,
                bg: None,
                hover,
                label: trash_label,
            },
            cx.listener(|this, _, win, cx| {
                cx.stop_propagation();
                this.delete_or_discard(win, cx);
            }),
        );
        let mic_btn = composer_icon_btn(
            ComposerIconBtnSpec {
                id: format!("ann-comp-mic-{tid}"),
                dbg: "ann-comp-mic",
                icon: IconName::Mic,
                fg: if dictating {
                    p.accent_text
                } else {
                    p.text_secondary
                },
                bg: dictating.then_some(p.accent_surface),
                hover,
                label: "Dictate comment",
            },
            move |_, _, cx| {
                cx.stop_propagation();
                let id = tid.clone();
                mic_state.update(cx, |s, cx| s.start_annotation_voice_dictation(id, cx));
            },
        );
        let cancel_btn = composer_pill_btn(
            ComposerPillBtnSpec {
                id: "ann-comp-cancel",
                label: "Cancel",
                bg: None,
                fg: p.text_primary,
                border: Some(p.hairline_strong),
                hover_bg: Some(hover),
                enabled: true,
            },
            cx.listener(|this, _, win, cx| {
                cx.stop_propagation();
                this.cancel(win, cx);
            }),
        );
        let save_btn = composer_pill_btn(
            ComposerPillBtnSpec {
                id: "ann-comp-save",
                label: "Save",
                bg: Some(save_bg),
                fg: save_fg,
                border: None,
                hover_bg: None,
                enabled: can_save,
            },
            cx.listener(|this, _, win, cx| {
                cx.stop_propagation();
                this.submit(win, cx);
            }),
        );

        let voice_strip = dictating
            .then(|| render_annotation_voice_strip(&self.voice_target_id, &snap, &self.state, &p));
        let save_err = self.save_error.clone();

        v_flex()
            .id(SharedString::from(format!(
                "ann-composer-{}",
                self.voice_target_id
            )))
            .debug_selector(|| "ann-comment-popover".into())
            .track_focus(&self.focus_handle)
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
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, win, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    cx.stop_propagation();
                    this.cancel(win, cx);
                }
            }))
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .child(Input::new(&self.input).small().appearance(false)),
            )
            .when_some(voice_strip, |col, strip| col.child(strip))
            .when_some(save_err, |col, err| {
                col.child(div().text_size(px(11.0)).text_color(p.danger).child(err))
            })
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(trash_btn)
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(mic_btn)
                            .child(cancel_btn)
                            .child(save_btn),
                    ),
            )
    }
}
