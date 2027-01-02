//! The window that signs an agent on another computer in with the browser of this one.

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FocusHandle, Focusable as _,
    InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, Subscription, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, v_flex};
use sage_host_protocol::rpc::LoginCode;

use crate::shell::DismissOverlay;
use sage_gpui_core::state::{AgentSignIn, AgentSignInStep, WorkbenchState};
use sage_gpui_core::ui::{ButtonTone, Dialog, REMOTE_COMPUTER_ICON, over_window, words};

pub(super) struct AgentSignInDialog {
    state: Entity<WorkbenchState>,
    shown: Option<AgentSignIn>,
    code: Entity<InputState>,
    focus: FocusHandle,
    focus_before: Option<FocusHandle>,
    _enter: Subscription,
}

impl AgentSignInDialog {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("Paste the code"));
        let enter = cx.subscribe(&code, |this, _, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.send(cx);
            }
        });
        Self {
            state,
            shown: None,
            code,
            focus: cx.focus_handle(),
            focus_before: None,
            _enter: enter,
        }
    }

    fn takes_code(&self) -> bool {
        self.shown.as_ref().is_some_and(|sign_in| {
            matches!(&sign_in.step, AgentSignInStep::Waiting { login, .. } if login.one_time_code.is_none())
        })
    }

    pub(super) fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.state.read(cx).hosts.agent_sign_in.clone();
        if next == self.shown {
            return;
        }
        let took_code = self.takes_code();
        if self.shown.is_none() {
            self.focus_before = window.focused(cx);
        }
        self.shown = next;
        if self.takes_code() != took_code {
            self.code
                .update(cx, |code, cx| code.set_value("", window, cx));
        }
        if self.shown.is_none() {
            if let Some(before) = self.focus_before.take() {
                window.focus(&before, cx);
            }
        } else if !took_code || !self.takes_code() {
            window.focus(&self.first_focus(cx), cx);
        }
        cx.notify();
    }

    fn first_focus(&self, cx: &App) -> FocusHandle {
        if self.takes_code() {
            self.code.focus_handle(cx)
        } else {
            self.focus.clone()
        }
    }

    fn send(&self, cx: &mut Context<Self>) {
        let code = LoginCode(self.code.read(cx).value().trim().to_owned());
        if !code.0.is_empty() {
            (self.state).update(cx, |state, cx| state.send_sign_in_code(code, cx));
        }
    }

    fn body(&self, sign_in: &AgentSignIn, cx: &App) -> Option<AnyElement> {
        let palette = self.state.read(cx).palette();
        let AgentSignInStep::Waiting { login, problem } = &sign_in.step else {
            return None;
        };
        let body = v_flex().mt(px(4.0)).gap(px(6.0));
        Some(match &login.one_time_code {
            Some(code) => body
                .child(
                    words(20.0, palette.text_primary, code.clone())
                        .debug_selector(|| "agent-sign-in-code".into())
                        .font_family(cx.theme().mono_font_family.clone()),
                )
                .into_any_element(),
            None => body
                .child(Input::new(&self.code).aria_label("Code").small())
                .when_some(*problem, |body, problem| {
                    body.child(words(12.0, palette.danger, problem))
                })
                .into_any_element(),
        })
    }

    pub(super) fn render(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sign_in = self.shown.as_ref()?;
        let palette = self.state.read(cx).palette();
        let does = |act: fn(&mut WorkbenchState, &mut Context<WorkbenchState>)| {
            let state = self.state.clone();
            move |_: &mut Window, cx: &mut App| state.update(cx, act)
        };
        let AgentSignIn {
            agent, computer, ..
        } = sign_in;
        let detail = match &sign_in.step {
            AgentSignInStep::Starting => format!("Asking {agent} for a sign-in page…"),
            AgentSignInStep::Waiting { login, .. } if login.one_time_code.is_some() => {
                "Open the sign-in page and enter this code there. This window closes when you are signed in.".into()
            }
            AgentSignInStep::Waiting { .. } => {
                "The sign-in page is open in your browser. Sign in there, then paste the code from that page.".into()
            }
            AgentSignInStep::Checking { .. } => "Checking the code…".into(),
            AgentSignInStep::Failed(reason) => reason.clone(),
        };
        let has_failed = matches!(sign_in.step, AgentSignInStep::Failed(_));
        let mut dialog = Dialog {
            id: "agent-sign-in",
            title: format!("Sign in to {agent} on {computer}").into(),
            detail: detail.into(),
            icon: Icon::new(REMOTE_COMPUTER_ICON).text_color(palette.accent),
            buttons: Vec::new(),
            focus: self.focus.clone(),
            palette,
        }
        .button(
            "agent-sign-in-cancel",
            if has_failed { "Close" } else { "Cancel" },
            ButtonTone::Plain,
            does(WorkbenchState::cancel_agent_sign_in),
        )
        .button(
            "agent-sign-in-terminal",
            "Use the terminal",
            ButtonTone::Plain,
            does(WorkbenchState::sign_in_with_terminal),
        );
        if let AgentSignInStep::Waiting { login, .. } = &sign_in.step {
            let (link, code) = (login.link.clone(), login.one_time_code.clone());
            let (label, tone) = match &code {
                Some(_) => ("Copy code and open page", ButtonTone::Primary),
                None => ("Open page again", ButtonTone::Plain),
            };
            let takes_code = code.is_none();
            dialog = dialog.button("agent-sign-in-open", label, tone, move |_, cx| {
                if let Some(code) = &code {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                }
                cx.open_url(&link);
            });
            if takes_code {
                let view = cx.weak_entity();
                dialog = dialog.button(
                    "agent-sign-in-send",
                    "Sign in",
                    ButtonTone::Primary,
                    move |_, cx| {
                        let _ = view.update(cx, |view, cx| view.send(cx));
                    },
                );
            }
        }
        if has_failed {
            dialog = dialog.button(
                "agent-sign-in-again",
                "Try again",
                ButtonTone::Primary,
                does(WorkbenchState::try_agent_sign_in_again),
            );
        }
        let escape = does(WorkbenchState::cancel_agent_sign_in);
        let card = div()
            .flex()
            .justify_center()
            .on_action(move |_: &DismissOverlay, window, cx| escape(window, cx))
            .child(dialog.card(self.body(sign_in, cx)));
        let first = self.first_focus(cx);
        Some(over_window(
            card,
            &self.focus,
            &first,
            palette,
            |_, _| {},
            window,
            cx,
        ))
    }
}
