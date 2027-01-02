//! Sign-in for a window on another computer. The agent's own command runs here and shows a
//! link; the person signs in with it over there, and the code comes back.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sage_acp_service::QuotaProbeTrigger;
use sage_core::error::{AppError, AppResult};
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::{HarnessLogin, LoginCode};

use crate::harness_discovery::check_version_can_sign_in;
use crate::harness_login::{RunningLogin, TOO_LATE, login_way};
use crate::local_engine::LocalHostEngine;

const LINK_LIMIT: Duration = Duration::from_secs(30);
const CODE_LIMIT: Duration = Duration::from_secs(60);
const LOGIN_LIMIT: Duration = Duration::from_secs(9 * 60);
const LOOK_EVERY: Duration = Duration::from_millis(50);
const MAX_CODE_BYTES: usize = 4096;

impl LocalHostEngine {
    /// `None` when the agent was signed in already.
    pub fn start_harness_login(&self, harness_id: &str) -> AppResult<Option<HarnessLogin>> {
        let mut harnesses = self.harness_definitions().into_iter();
        let harness = harnesses.find(|harness| harness.id == harness_id);
        let (Some(way), Some(harness)) = (login_way(harness_id), harness) else {
            return Err(AppError::InvalidRequest(
                "This agent can only be signed in with the terminal.".into(),
            ));
        };
        check_version_can_sign_in(&harness)?;
        let program = match harness_id {
            "claude-code" => self.inner.harnesses.claude_cli_path(),
            _ => harness.resolved_path.map(PathBuf::from),
        };
        let program = program.ok_or_else(|| {
            AppError::InvalidRequest(format!(
                "{} was not found on the remote host.",
                harness.name
            ))
        })?;
        let registry = self.inner.harnesses.binding_registry();
        let config_dir = registry.config_dir(harness_id);
        let login = RunningLogin::start(way, harness.name, &program, config_dir)?;
        self.inner.logins.replace(Arc::clone(&login));
        let (logins, login_id) = (Arc::downgrade(&self.inner.logins), login.id.clone());
        self.inner.tokio.spawn(async move {
            tokio::time::sleep(LOGIN_LIMIT).await;
            if let Some(logins) = logins.upgrade() {
                logins.end(&login_id);
            }
        });

        let give_up = Instant::now() + LINK_LIMIT;
        let failure = loop {
            let ended = login.ended();
            if ended.is_some() {
                std::thread::sleep(LOOK_EVERY);
            } else if let Some(shown) = login.shown() {
                return Ok(Some(shown));
            }
            match ended {
                Some(status) if status.success() => {
                    self.inner.logins.end(&login.id);
                    self.harness_signed_in(harness_id);
                    return Ok(None);
                }
                Some(_) => break login.why_it_failed(),
                None if Instant::now() > give_up => {
                    let name = &login.name;
                    break AppError::InvalidRequest(format!(
                        "{name} gave no link to sign in with."
                    ));
                }
                None => std::thread::sleep(LOOK_EVERY),
            }
        };
        self.inner.logins.end(&login.id);
        Err(failure)
    }

    /// Waits until the agent has signed in, after `code` when the person got one to paste.
    pub fn finish_harness_login(&self, login_id: &str, code: Option<&LoginCode>) -> AppResult<()> {
        let too_late = || AppError::InvalidRequest(TOO_LATE.into());
        let login = self.inner.logins.find(login_id).ok_or_else(too_late)?;
        let code = code.map(|code| code.0.trim());
        if let Some(code) = code {
            if code.is_empty()
                || code.len() > MAX_CODE_BYTES
                || code.contains(|letter: char| letter.is_whitespace() || letter.is_control())
            {
                return Err(AppError::InvalidRequest(
                    "That is not the whole code.".into(),
                ));
            }
            login.send(code)?;
        }
        let give_up = code.map(|_| Instant::now() + CODE_LIMIT);
        let outcome = loop {
            if let Some(status) = login.ended() {
                std::thread::sleep(LOOK_EVERY);
                break match code {
                    _ if status.success() => Ok(()),
                    Some(_) => Err(AppError::InvalidRequest(format!(
                        "{} did not accept the code. Try again to get a new one, or use the terminal to see what it says.",
                        login.name
                    ))),
                    None => Err(login.why_it_failed()),
                };
            }
            if give_up.is_some_and(|limit| Instant::now() > limit)
                || self.inner.logins.find(login_id).is_none()
            {
                break Err(too_late());
            }
            std::thread::sleep(LOOK_EVERY);
        };
        self.inner.logins.end(login_id);
        if outcome.is_ok() {
            self.harness_signed_in(login.way.harness_id);
        }
        outcome
    }

    pub fn cancel_harness_login(&self, login_id: &str) {
        self.inner.logins.end(login_id);
    }

    pub fn harness_signed_in(&self, harness_id: &str) {
        let harnesses = &self.inner.harnesses;
        if let Some(record) = harnesses.binding_registry().for_harness(harness_id) {
            record.clear_recorded_sign_in();
        }
        harnesses.binding_registry().note_auth_changed(harness_id);
        harnesses.invalidate_probe_caches();
        let _ = self
            .settings()
            .invalidate_harness_model_fingerprint(harness_id);
        self.inner
            .acp
            .invalidate_quota_probe_cache(Some(harness_id));
        self.set_preferred_harness_id(Some(harness_id.to_owned()));
        self.spawn_prewarm_after_sign_in(harness_id.to_owned());
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::OnDemand {
            harness_id: harness_id.to_owned(),
        });
        self.emit(HostEvent::HarnessesUpdated);
    }
}
