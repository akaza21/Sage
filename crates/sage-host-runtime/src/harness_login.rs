//! The sign-in commands of agents that run for a window on another computer: what they show,
//! and the code they take.

use std::io::{Read, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};

use sage_acp_core::{bounded_redacted_output, inherited_environment, known_harness_spec};
use sage_core::error::{AppError, AppResult};
use sage_core::sync::lock;
use sage_host_protocol::rpc::HarnessLogin;
use sage_process::process_tree::ProcessTree;
use sage_process::spawn::spawn_suspended_std;
use url::Url;
use uuid::Uuid;

const MAX_OUTPUT_BYTES: usize = 64 * 1024;
const MAX_LINK_BYTES: usize = 16 * 1024;
const MAX_REASON_BYTES: usize = 300;
pub(crate) const TOO_LATE: &str = "The sign-in took too long. Try again.";

pub(crate) struct LoginWay {
    pub(crate) harness_id: &'static str,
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

pub(crate) fn login_way(harness_id: &str) -> Option<&'static LoginWay> {
    LOGIN_WAYS.iter().find(|way| way.harness_id == harness_id)
}

pub fn can_sign_in_from_another_computer(harness_id: &str) -> bool {
    login_way(harness_id).is_some()
}

/// The link as a browser may open it, when it leads to the sign-in of this agent.
pub fn login_link(harness_id: &str, shown: &str) -> Option<String> {
    let way = login_way(harness_id).filter(|_| shown.len() <= MAX_LINK_BYTES)?;
    let url = Url::parse(shown).ok()?;
    let host = url.host_str()?;
    let is_known = way.link_hosts.iter().any(|known| {
        host.strip_suffix(known)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    });
    let is_plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none();
    (is_known && is_plain).then(|| url.into())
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
    pub(crate) fn find(&self, login_id: &str) -> Option<Arc<RunningLogin>> {
        let running = lock(&self.0);
        running.iter().find(|login| login.id == login_id).cloned()
    }

    pub(crate) fn replace(&self, login: Arc<RunningLogin>) {
        let mut running = lock(&self.0);
        for other in running.extract_if(.., |other| other.way.harness_id == login.way.harness_id) {
            other.tree.terminate();
        }
        running.push(login);
    }

    pub(crate) fn end(&self, login_id: &str) {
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

pub(crate) struct RunningLogin {
    pub(crate) id: String,
    pub(crate) way: &'static LoginWay,
    pub(crate) name: String,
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
    pub(crate) fn start(
        way: &'static LoginWay,
        name: String,
        program: &Path,
        config_dir: Option<String>,
    ) -> AppResult<Arc<Self>> {
        let failed = || AppError::InvalidRequest(format!("Could not start {name} to sign in."));
        let mut command = Command::new(program);
        command
            .args(way.arguments)
            .env_clear()
            .envs(inherited_environment())
            .env("BROWSER", "true")
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(spec) = known_harness_spec(way.harness_id) {
            command.envs(spec.launch_env.iter().copied());
            if let (Some(name), Some(folder)) = (spec.config_dir_env_var, config_dir) {
                command.env(name, folder);
            }
        }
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

    pub(crate) fn ended(&self) -> Option<ExitStatus> {
        let status = lock(&self.child).try_wait().ok().flatten();
        if status.is_some() {
            self.tree.mark_root_reaped();
        }
        status
    }

    fn said(&self) -> String {
        without_terminal_codes(&String::from_utf8_lossy(&lock(&self.said)))
    }

    pub(crate) fn shown(&self) -> Option<HarnessLogin> {
        let said = self.said();
        let whole = &said[..said.rfind(char::is_whitespace)?];
        let mut words = whole.split_whitespace();
        let link = words.find_map(|word| login_link(self.way.harness_id, word))?;
        let one_time_code = words.find(|word| is_one_time_code(word));
        (one_time_code.is_some() || !self.way.shows_code).then(|| HarnessLogin {
            login_id: self.id.clone(),
            link,
            one_time_code: one_time_code
                .filter(|_| self.way.shows_code)
                .map(str::to_owned),
        })
    }

    pub(crate) fn send(&self, code: &str) -> AppResult<()> {
        let mut input = lock(&self.input);
        let sent = input.as_mut().is_some_and(|input| {
            let line = format!("{code}\n");
            input.write_all(line.as_bytes()).is_ok() && input.flush().is_ok()
        });
        sent.then_some(())
            .ok_or_else(|| AppError::InvalidRequest(TOO_LATE.into()))
    }

    pub(crate) fn why_it_failed(&self) -> AppError {
        let name = &self.name;
        let said = self.said();
        if self.way.harness_id == "codex"
            && said
                .to_lowercase()
                .contains("device code login is not enabled")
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
