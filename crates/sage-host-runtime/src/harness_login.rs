//! Sign-in for a window on another computer. The agent's own command runs here and shows a
//! link; the person signs in with it over there, and the code comes back.

use std::io::{Read, Write as _};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sage_acp_core::{bounded_redacted_output, inherited_environment, known_harness_spec};
use sage_acp_service::QuotaProbeTrigger;
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_host_protocol::event::HostEvent;
use sage_host_protocol::rpc::{HarnessLogin, LoginCode};
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_std;
use url::Url;
use uuid::Uuid;

use crate::local_engine::LocalHostEngine;

const LINK_LIMIT: Duration = Duration::from_secs(30);
const CODE_LIMIT: Duration = Duration::from_secs(60);
const LOGIN_LIMIT: Duration = Duration::from_secs(9 * 60);
const LOOK_EVERY: Duration = Duration::from_millis(50);
const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_LINK_BYTES: usize = 16 * 1024;
const MAX_CODE_BYTES: usize = 4096;
const MAX_REASON_BYTES: usize = 300;
const TOO_LATE: &str = "The sign-in took too long. Try again.";

struct LoginWay {
    harness_id: &'static str,
    arguments: &'static [&'static str],
    link_hosts: &'static [&'static str],
    shows_code: bool,
}

const LOGIN_WAYS: [LoginWay; 3] = [
    LoginWay {
        harness_id: "claude-code",
        arguments: &["auth", "login"],
        link_hosts: &["claude.ai", "claude.com", "anthropic.com"],
        shows_code: false,
    },
    LoginWay {
        harness_id: "codex",
        arguments: &["login", "--device-auth"],
        link_hosts: &["auth.openai.com"],
        shows_code: true,
    },
    LoginWay {
        harness_id: "antigravity",
        arguments: &["login", "--no-browser"],
        link_hosts: &["accounts.google.com"],
        shows_code: false,
    },
];

fn login_way(harness_id: &str) -> Option<&'static LoginWay> {
    LOGIN_WAYS.iter().find(|way| way.harness_id == harness_id)
}

pub fn can_sign_in_from_another_computer(harness_id: &str) -> bool {
    login_way(harness_id).is_some()
}

pub fn is_login_link(harness_id: &str, link: &str) -> bool {
    let Some(way) = login_way(harness_id).filter(|_| link.len() <= MAX_LINK_BYTES) else {
        return false;
    };
    Url::parse(link).is_ok_and(|url| {
        let known = |host: &str| {
            way.link_hosts.iter().any(|known| {
                host.strip_suffix(known)
                    .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            })
        };
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.host_str().is_some_and(known)
    })
}

pub fn is_one_time_code(word: &str) -> bool {
    let is_part = |part: &str| {
        (3..=8).contains(&part.len())
            && (part.bytes()).all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    };
    word.split_once('-')
        .is_some_and(|(first, second)| is_part(first) && is_part(second))
}

#[derive(Default)]
pub(crate) struct RunningLogins(Mutex<Vec<Arc<RunningLogin>>>);

impl RunningLogins {
    fn find(&self, login_id: &str) -> Option<Arc<RunningLogin>> {
        let running = lock(&self.0);
        running.iter().find(|login| login.id == login_id).cloned()
    }

    fn replace(&self, login: Arc<RunningLogin>) {
        let mut running = lock(&self.0);
        for other in running.extract_if(.., |other| other.way.harness_id == login.way.harness_id) {
            other.tree.terminate();
        }
        running.push(login);
    }

    fn end(&self, login_id: &str) {
        for login in lock(&self.0).extract_if(.., |login| login.id == login_id) {
            login.tree.terminate();
        }
    }

    pub(crate) fn end_all(&self) {
        for login in lock(&self.0).drain(..) {
            login.tree.terminate();
        }
    }
}

struct RunningLogin {
    id: String,
    way: &'static LoginWay,
    name: String,
    child: Mutex<Child>,
    tree: ProcessTree,
    input: Mutex<Option<ChildStdin>>,
    said: Arc<Mutex<Vec<u8>>>,
}

impl Drop for RunningLogin {
    fn drop(&mut self) {
        self.tree.terminate();
        let child = self.child.get_mut();
        let child = child.unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl RunningLogin {
    fn start(way: &'static LoginWay, name: String, mut command: Command) -> AppResult<Arc<Self>> {
        let failed = || AppError::InvalidRequest(format!("Could not start {name} to sign in."));
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = spawn_suspended_std(&mut command).map_err(|_| failed())?;
        let tree = match ProcessTree::contain_blocking(&child) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed());
            }
        };
        let said = Arc::<Mutex<Vec<u8>>>::default();
        if let Some(output) = child.stdout.take() {
            keep_what_is_said(output, Arc::clone(&said));
        }
        if let Some(errors) = child.stderr.take() {
            keep_what_is_said(errors, Arc::clone(&said));
        }
        let input = Mutex::new(child.stdin.take());
        Ok(Arc::new(Self {
            id: Uuid::new_v4().to_string(),
            way,
            name,
            child: Mutex::new(child),
            tree,
            input,
            said,
        }))
    }

    fn ended(&self) -> Option<ExitStatus> {
        let status = lock(&self.child).try_wait().ok().flatten();
        if status.is_some() {
            self.tree.mark_root_reaped();
        }
        status
    }

    fn said(&self) -> String {
        without_terminal_codes(&String::from_utf8_lossy(&lock(&self.said)))
    }

    fn shown(&self) -> Option<HarnessLogin> {
        let said = self.said();
        let whole = &said[..said.rfind(char::is_whitespace)?];
        let mut words = whole.split_whitespace();
        let link = words.find(|word| is_login_link(self.way.harness_id, word))?;
        let one_time_code = words.find(|word| is_one_time_code(word));
        (one_time_code.is_some() || !self.way.shows_code).then(|| HarnessLogin {
            login_id: self.id.clone(),
            link: link.to_owned(),
            one_time_code: one_time_code
                .filter(|_| self.way.shows_code)
                .map(str::to_owned),
        })
    }

    fn send(&self, code: &str) -> AppResult<()> {
        let mut input = lock(&self.input);
        let sent = input.as_mut().is_some_and(|input| {
            let line = format!("{code}\n");
            input.write_all(line.as_bytes()).is_ok() && input.flush().is_ok()
        });
        sent.then_some(())
            .ok_or_else(|| AppError::InvalidRequest(TOO_LATE.into()))
    }

    fn why_it_failed(&self) -> AppError {
        let name = &self.name;
        let said = self.said();
        let lower = said.to_lowercase();
        if self.way.harness_id == "codex"
            && [
                "device code login is not enabled",
                "failed with status 403",
                "failed with status 404",
            ]
            .iter()
            .any(|words| lower.contains(words))
        {
            return AppError::InvalidRequest(
                "Your ChatGPT account does not allow this sign-in yet. Turn on device code login in the security settings of ChatGPT, then try again.".into(),
            );
        }
        let reason = said.lines().rev().map(str::trim).find(|line| {
            let line = line.to_lowercase();
            line.contains("error") || line.contains("failed")
        });
        AppError::InvalidRequest(match reason {
            Some(reason) => {
                let reason = bounded_redacted_output(reason, MAX_REASON_BYTES);
                format!("{name} did not sign in. It said: {reason}")
            }
            None => format!("{name} did not sign in. Try again."),
        })
    }
}

fn keep_what_is_said(mut output: impl Read + Send + 'static, said: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut chunk = [0_u8; 4096];
        while let Ok(read @ 1..) = output.read(&mut chunk) {
            let mut said = lock(&said);
            let room = MAX_OUTPUT_BYTES.saturating_sub(said.len());
            said.extend_from_slice(&chunk[..read.min(room)]);
        }
    });
}

fn without_terminal_codes(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(letter) = rest.next() {
        if letter != '\u{1b}' {
            plain.push(letter);
            continue;
        }
        match rest.next() {
            Some('[') => {
                rest.find(|end| ('@'..='~').contains(end));
            }
            Some(']') => {
                rest.find(|end| matches!(end, '\u{7}' | '\\'));
            }
            _ => {}
        }
    }
    plain
}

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
        let program = match harness_id {
            "claude-code" => self.inner.harnesses.claude_cli_path(),
            _ => harness.resolved_path.map(Into::into),
        };
        let program = program.ok_or_else(|| {
            AppError::InvalidRequest(format!("{} was not found on this computer.", harness.name))
        })?;
        let mut command = Command::new(program);
        command
            .args(way.arguments)
            .env_clear()
            .envs(inherited_environment())
            .env("BROWSER", "true")
            .env("NO_COLOR", "1");
        if let Some(spec) = known_harness_spec(harness_id) {
            command.envs(spec.launch_env.iter().copied());
            let registry = self.inner.harnesses.binding_registry();
            if let (Some(name), Some(folder)) =
                (spec.config_dir_env_var, registry.config_dir(harness_id))
            {
                command.env(name, folder);
            }
        }
        let login = RunningLogin::start(way, harness.name, command)?;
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
        let give_up = Instant::now()
            + if code.is_some() {
                CODE_LIMIT
            } else {
                LOGIN_LIMIT
            };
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
            if Instant::now() > give_up || self.inner.logins.find(login_id).is_none() {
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

    pub(crate) fn harness_signed_in(&self, harness_id: &str) {
        let harnesses = &self.inner.harnesses;
        if let Some(record) = harnesses.binding_registry().for_harness(harness_id) {
            record.clear_recorded_sign_in();
        }
        harnesses.invalidate_probe_caches();
        self.spawn_prewarm_available_harnesses();
        self.spawn_quota_probe_with_trigger(QuotaProbeTrigger::OnDemand {
            harness_id: harness_id.to_owned(),
        });
        self.emit(HostEvent::HarnessesUpdated);
    }
}
