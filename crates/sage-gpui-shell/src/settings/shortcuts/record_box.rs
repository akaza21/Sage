use gpui::{
    AnyElement, Context, FocusHandle, InteractiveElement as _, KeybindingKeystroke, Keystroke,
    ParentElement as _, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use super::ShortcutsPage;
use crate::shell::{Command, choose_keys, keys_text, pressed_keys};
use sage_gpui_core::theme::{SagePalette, ui_px};
use sage_gpui_core::ui::{key_caps, modal_card, over_window};

const HOW_TO_SAVE: &str = "Press desired key combination and then press ENTER.";

pub(super) struct RecordBox {
    command: &'static Command,
    pressed: Option<Pressed>,
    focus: FocusHandle,
    returns_to: Option<FocusHandle>,
    _keys: Subscription,
}

struct Pressed {
    keys: KeybindingKeystroke,
    can_save: bool,
    warning: Option<SharedString>,
}

impl ShortcutsPage {
    pub(super) fn record(
        &mut self,
        command: &'static Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = cx.focus_handle();
        let page = cx.weak_entity();
        let box_focus = focus.clone();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if box_focus.is_focused(window) {
                cx.stop_propagation();
                page.update(cx, |page, cx| page.press(&event.keystroke, window, cx))
                    .ok();
            }
        });
        self.recording = Some(RecordBox {
            command,
            pressed: None,
            focus,
            returns_to: window.focused(cx),
            _keys: keys,
        });
        cx.notify();
    }

    fn press(&mut self, typed: &Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        let command = recording.command;
        match typed.key.as_str() {
            _ if typed.is_modifier_key() => {}
            "escape" if !typed.modifiers.modified() => self.close_record_box(window, cx),
            "enter" if !typed.modifiers.modified() => {
                let Some(pressed) = recording.pressed.as_ref().filter(|it| it.can_save) else {
                    return;
                };
                let keys = pressed.keys.clone();
                let saved =
                    self.change_store(cx, |store, cx| choose_keys(command, Some(&keys), store, cx));
                if saved.is_some() {
                    self.close_record_box(window, cx);
                }
            }
            _ => {
                let keys = pressed_keys(typed, cx);
                let problem = command.why_not_possible(&keys, cx);
                let others = command.others_with(&keys, cx);
                let others: Vec<_> = others.iter().map(|other| other.label).collect();
                recording.pressed = Some(Pressed {
                    keys,
                    can_save: problem.is_none(),
                    warning: problem.map(SharedString::from).or_else(|| {
                        (!others.is_empty()).then(|| {
                            let others = others.join(", ");
                            format!("Already used by {others}. ENTER moves it here.").into()
                        })
                    }),
                });
                cx.notify();
            }
        }
    }

    fn close_record_box(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let returns_to = self.recording.take().and_then(|it| it.returns_to);
        if let Some(focus) = returns_to {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn render_record_box(
        &self,
        palette: SagePalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let recording = self.recording.as_ref()?;
        let pressed = recording.pressed.as_ref();
        let keys = pressed.map(|pressed| keys_text(&pressed.keys));
        let warning = pressed.and_then(|pressed| pressed.warning.clone());
        let card = modal_card(400.0, &palette)
            .mt(px(120.0))
            .mb_auto()
            .max_w(gpui::relative(0.94))
            .rounded(px(8.0))
            .p(px(16.0))
            .gap(px(10.0))
            .text_size(ui_px(13.0))
            .text_color(palette.text_primary)
            .id("record-shortcut")
            .debug_selector(|| "record-shortcut".into())
            .track_focus(&recording.focus)
            .role(Role::Dialog)
            .aria_label(format!("Shortcut for {}", recording.command.label))
            .aria_description(warning.clone().unwrap_or_else(|| HOW_TO_SAVE.into()))
            .child(div().text_center().child(HOW_TO_SAVE))
            .child(
                h_flex()
                    .h(px(28.0))
                    .px(px(8.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(palette.accent)
                    .bg(palette.subcard)
                    .child(match &keys {
                        Some(keys) => div().child(keys.clone()),
                        None => div()
                            .text_color(palette.text_muted)
                            .child(recording.command.label),
                    }),
            )
            .when_some(keys, |card, keys| {
                card.child(h_flex().justify_center().child(key_caps(&keys, palette)))
            })
            .when_some(warning, |card, warning| {
                card.child(
                    div()
                        .debug_selector(|| "record-shortcut-warning".into())
                        .text_center()
                        .text_color(palette.warning)
                        .child(warning),
                )
            });
        let page = cx.weak_entity();
        let cancel = move |window: &mut Window, cx: &mut gpui::App| {
            page.update(cx, |page, cx| page.close_record_box(window, cx))
                .ok();
        };
        Some(over_window(
            card,
            &recording.focus,
            &recording.focus,
            palette,
            cancel,
            window,
            cx,
        ))
    }
}
