//! Sign-in of an agent on another computer: its link opens in the browser here, and the code
//! goes back to it. The terminal stays the other way.

#[path = "harness_terminal.rs"]
mod harness_terminal;

use gpui::Context;
use sage_core::error::AppResult;
use sage_host_protocol::id::HostId;
use sage_host_protocol::rpc::{HarnessLogin, LoginCode};
use sage_host_runtime::can_sign_in_from_another_computer;
use uuid::Uuid;

use super::WorkbenchState;

const NOT_THE_WHOLE_CODE: &str = "Copy all of the code, also the part after the #.";

#[derive(Clone, PartialEq, Eq)]
pub struct AgentSignIn {
    attempt: Uuid,
    host_id: HostId,
    harness_id: String,
    pub agent: String,
    pub computer: String,
    pub step: AgentSignInStep,
}

#[derive(Clone, PartialEq, Eq)]
pub enum AgentSignInStep {
    Starting,
    Waiting {
        login: HarnessLogin,
        problem: Option<&'static str>,
    },
    Checking {
        login_id: String,
    },
    Failed(String),
}

impl AgentSignIn {
    fn login_id(&self) -> Option<&str> {
        match &self.step {
            AgentSignInStep::Waiting { login, .. } => Some(&login.login_id),
            AgentSignInStep::Checking { login_id } => Some(login_id),
            AgentSignInStep::Starting | AgentSignInStep::Failed(_) => None,
        }
    }
}

impl WorkbenchState {
    pub fn is_signing_in(&self) -> bool {
        self.hosts.sign_in_question.is_some() || self.hosts.agent_sign_in.is_some()
    }

    pub(in crate::state) fn note_signed_in(&mut self, harness_id: String, cx: &mut Context<Self>) {
        self.harness_signed_in_at
            .insert(harness_id.clone(), sage_core::time::now_millis());
        if self.active_host_id().is_local() {
            self.harnesses = self.runtime.harness_definitions();
        }
        self.request_harness_models_async(harness_id, cx);
        self.push_toast("Signed in successfully.", false);
        cx.notify();
    }

    pub fn has_sign_in_window(&self, harness_id: &str) -> bool {
        matches!(self.active_host_id(), HostId::Remote(host) if self.runtime.remote_host_signs_agents_in(host))
            && can_sign_in_from_another_computer(harness_id)
    }

    pub fn sign_in_to_harness(&mut self, harness_id: String, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        let harness = self.harnesses.iter().find(|h| h.id == harness_id);
        let agent = harness.map(|harness| harness.name.clone());
        let Some(agent) = agent.filter(|_| self.has_sign_in_window(&harness_id)) else {
            self.start_harness_sign_in_async(host_id, harness_id, cx);
            return;
        };
        self.cancel_agent_sign_in(cx);
        let computer = self.host_display_name(&host_id);
        self.ask_for_sign_in_link(
            AgentSignIn {
                attempt: Uuid::new_v4(),
                host_id,
                harness_id,
                agent,
                computer,
                step: AgentSignInStep::Starting,
            },
            cx,
        );
    }

    pub fn try_agent_sign_in_again(&mut self, cx: &mut Context<Self>) {
        if let Some(mut sign_in) = self.hosts.agent_sign_in.take() {
            sign_in.attempt = Uuid::new_v4();
            sign_in.step = AgentSignInStep::Starting;
            self.ask_for_sign_in_link(sign_in, cx);
        }
    }

    pub fn cancel_agent_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(sign_in) = self.hosts.agent_sign_in.take() else {
            return;
        };
        if let Some(login_id) = sign_in.login_id() {
            self.end_agent_login(sign_in.host_id, login_id.to_owned(), cx);
        }
        cx.notify();
    }

    pub fn sign_in_with_terminal(&mut self, cx: &mut Context<Self>) {
        if let Some(sign_in) = &self.hosts.agent_sign_in {
            let (host_id, harness_id) = (sign_in.host_id, sign_in.harness_id.clone());
            self.cancel_agent_sign_in(cx);
            self.start_harness_sign_in_async(host_id, harness_id, cx);
        }
    }

    pub fn send_sign_in_code(&mut self, code: LoginCode, cx: &mut Context<Self>) {
        let Some(sign_in) = &mut self.hosts.agent_sign_in else {
            return;
        };
        let AgentSignInStep::Waiting { login, problem } = &mut sign_in.step else {
            return;
        };
        if sign_in.harness_id == "claude-code" && !code.0.contains('#') {
            *problem = Some(NOT_THE_WHOLE_CODE);
            cx.notify();
            return;
        }
        let login_id = login.login_id.clone();
        sign_in.step = AgentSignInStep::Checking {
            login_id: login_id.clone(),
        };
        self.finish_agent_sign_in(login_id, Some(code), cx);
        cx.notify();
    }

    fn ask_for_sign_in_link(&mut self, sign_in: AgentSignIn, cx: &mut Context<Self>) {
        let (attempt, host_id) = (sign_in.attempt, sign_in.host_id);
        let (runtime, harness_id) = (self.runtime.clone(), sign_in.harness_id.clone());
        self.hosts.agent_sign_in = Some(sign_in);
        cx.spawn(async move |this, cx| {
            let answer = runtime.start_harness_login(host_id, &harness_id).await;
            let _ = this.update(cx, |s, cx| {
                s.show_sign_in_link(attempt, host_id, answer, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn show_sign_in_link(
        &mut self,
        attempt: Uuid,
        host_id: HostId,
        answer: AppResult<Option<HarnessLogin>>,
        cx: &mut Context<Self>,
    ) {
        let current = self.hosts.agent_sign_in.as_mut();
        let Some(sign_in) = current.filter(|sign_in| sign_in.attempt == attempt) else {
            if let Ok(Some(login)) = answer {
                self.end_agent_login(host_id, login.login_id, cx);
            }
            return;
        };
        match answer {
            Ok(Some(login)) => {
                let login_id = login.login_id.clone();
                let (link, shows_code) = (login.link.clone(), login.one_time_code.is_some());
                sign_in.step = AgentSignInStep::Waiting {
                    login,
                    problem: None,
                };
                if shows_code {
                    self.finish_agent_sign_in(login_id, None, cx);
                } else {
                    cx.open_url(&link);
                }
                cx.notify();
            }
            Ok(None) => self.end_agent_sign_in(Ok(()), cx),
            Err(error) => self.end_agent_sign_in(Err(error), cx),
        }
    }

    fn finish_agent_sign_in(
        &mut self,
        login_id: String,
        code: Option<LoginCode>,
        cx: &mut Context<Self>,
    ) {
        let Some(sign_in) = &self.hosts.agent_sign_in else {
            return;
        };
        let (attempt, host_id) = (sign_in.attempt, sign_in.host_id);
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let outcome = runtime.finish_harness_login(host_id, login_id, code).await;
            let _ = this.update(cx, |s, cx| {
                let current = s.hosts.agent_sign_in.as_ref();
                if current.is_some_and(|sign_in| sign_in.attempt == attempt) {
                    s.end_agent_sign_in(outcome, cx);
                }
            });
        })
        .detach();
    }

    fn end_agent_sign_in(&mut self, outcome: AppResult<()>, cx: &mut Context<Self>) {
        match (outcome, &mut self.hosts.agent_sign_in) {
            (Err(error), Some(sign_in)) => {
                sign_in.step = AgentSignInStep::Failed(error.public_message());
                cx.notify();
            }
            (Ok(()), current) => {
                if let Some(sign_in) = current.take() {
                    self.note_signed_in(sign_in.harness_id, cx);
                }
            }
            (Err(_), None) => {}
        }
    }

    fn end_agent_login(&self, host_id: HostId, login_id: String, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        cx.spawn(async move |_, _| {
            let _ = runtime.cancel_harness_login(host_id, login_id).await;
        })
        .detach();
    }
}
