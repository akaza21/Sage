use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterRuntimeError, MessageFields, OrAdapterError, RefusalDetail,
};
use sage_domain::harness::{OfferedAuthKind, OfferedAuthMethod};

use super::{PendingRequest, StandardAcpRuntime, sending, session_ops::SessionOpen};

const MAX_METHODS: usize = 8;
const MAX_FIELD_CHARS: usize = 64;
const MAX_DESC_CHARS: usize = 200;
const MAX_TERMINAL_ARGS: usize = 8;
const NOTICE_CHARS: usize = 480;

#[derive(Debug, Default)]
pub(super) struct SignIn {
    pub(super) methods: Vec<OfferedAuthMethod>,
    attempted: bool,
    pub(super) pending_open: Option<SessionOpen>,
}

impl SignIn {
    fn no_input_method(&self) -> Option<&OfferedAuthMethod> {
        let mut agents = self
            .methods
            .iter()
            .filter(|method| method.kind == OfferedAuthKind::Agent);
        let only = agents.next()?;
        (!self.attempted && agents.next().is_none()).then_some(only)
    }

    fn notice(&self, label: &str) -> String {
        if self.methods.is_empty() {
            return format!("{label} needs sign-in and offered no sign-in method.");
        }
        let offered: Vec<_> = self
            .methods
            .iter()
            .map(|method| describe(method, self.attempted))
            .collect();
        let notice = format!("{label} needs sign-in. It offers: {}.", offered.join("; "));
        clipped(&notice, NOTICE_CHARS)
    }
}

fn describe(method: &OfferedAuthMethod, attempted: bool) -> String {
    let how = match (method.kind, &method.env_var) {
        (OfferedAuthKind::Agent, _) if attempted => {
            "Sage tried it and the agent did not accept it; sign in outside Sage".to_owned()
        }
        (OfferedAuthKind::Agent, _) => "Sage signs in for you".to_owned(),
        (OfferedAuthKind::EnvVar, Some(name)) => {
            format!("set {name} and add it to the agent's passed-through variables")
        }
        (OfferedAuthKind::EnvVar, None) => "an environment variable".to_owned(),
        (OfferedAuthKind::Terminal, _) if method.terminal_args.is_empty() => {
            "run the agent in a terminal".to_owned()
        }
        (OfferedAuthKind::Terminal, _) => format!(
            "run the agent in a terminal with {}",
            method.terminal_args.join(" ")
        ),
        (OfferedAuthKind::Other, _) => return method.name.clone(),
    };
    format!("{} ({how})", method.name)
}

pub(crate) fn parse_auth_methods(response: &Value) -> Vec<OfferedAuthMethod> {
    response
        .pointer("/result/authMethods")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_METHODS)
        .filter_map(auth_method)
        .collect()
}

fn auth_method(value: &Value) -> Option<OfferedAuthMethod> {
    let owned = |text: Option<&str>| text.filter(|text| bounded(text)).map(str::to_owned);
    let mut method = OfferedAuthMethod {
        id: owned(value.text("id"))?,
        name: owned(value.text("name"))?,
        description: value.text("description").and_then(bounded_description),
        kind: OfferedAuthKind::Other,
        terminal_args: Vec::new(),
        env_var: None,
    };
    match value.text("type") {
        None | Some("agent") => method.kind = OfferedAuthKind::Agent,
        Some("env_var") => {
            method.kind = OfferedAuthKind::EnvVar;
            let listed = value.pointer("/vars/0/name").and_then(Value::as_str);
            method.env_var = owned(value.text("varName")).or_else(|| owned(listed));
        }
        Some("terminal") => {
            method.kind = OfferedAuthKind::Terminal;
            let args = value.list("args").into_iter().flatten();
            method.terminal_args = args
                .take(MAX_TERMINAL_ARGS)
                .filter_map(|arg| owned(arg.as_str()))
                .collect();
        }
        Some(_) => {}
    }
    Some(method)
}

fn bounded(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= MAX_FIELD_CHARS
        && !text.chars().any(char::is_control)
}

fn bounded_description(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(clipped(trimmed, MAX_DESC_CHARS))
}

fn clipped(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_owned();
    }
    text.chars().take(chars - 1).chain(['…']).collect()
}

impl StandardAcpRuntime {
    pub(super) fn sign_in_required(&mut self) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Some(method_id) = self.sign_in.no_input_method().map(|m| m.id.clone()) {
            self.sign_in.attempted = true;
            return sending(self.request(
                PendingRequest::Authenticate,
                "authenticate",
                json!({"methodId": method_id}),
            )?);
        }
        self.refuse_sign_in()
    }

    pub(super) fn authenticate_response(
        &mut self,
        value: Value,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        if value.get("error").is_some() || !value.get("result").is_some_and(Value::is_object) {
            return self.refuse_sign_in();
        }
        self.open_session_again()
    }

    pub(super) fn open_session_again(&mut self) -> Result<AdapterBatch, AdapterRuntimeError> {
        let open = self.sign_in.pending_open.clone().or_frame()?;
        self.handshake
            .reopen_session_as(self.next_id())
            .or_frame()?;
        sending(self.open_session(open)?)
    }

    fn refuse_sign_in(&mut self) -> Result<AdapterBatch, AdapterRuntimeError> {
        let notice = self.sign_in.notice(self.profile.agent_label);
        let offered = self.sign_in.methods.clone();
        self.source.record_sign_in(&notice, offered.clone());
        self.refusal_detail = RefusalDetail::with_auth_methods(
            Some(&notice),
            Some(self.profile.remediation),
            offered,
        );
        Err(AdapterRuntimeError::SignInRequired)
    }
}
