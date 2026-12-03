//! ACP sign-in: the agent lists `authMethods` in its `initialize` result and
//! refuses `session/new` with `auth_required` until the client calls
//! `authenticate`.

use serde_json::{Value, json};

use crate::acp::bindings::adapter::{AdapterBatch, AdapterRuntimeError, RefusalDetail};
use sage_acp_protocol::intent::{ExternalId, ModelId};
use sage_domain::harness::{OfferedAuthKind, OfferedAuthMethod};

use super::{PendingRequest, StandardAcpRuntime};

const MAX_METHODS: usize = 8;
const MAX_FIELD_CHARS: usize = 64;
const MAX_DESC_CHARS: usize = 200;
const MAX_TERMINAL_ARGS: usize = 8;
const NOTICE_CHARS: usize = 480;

#[derive(Debug, Clone, PartialEq, Eq)]
enum AuthKind {
    /// The agent signs in by itself once asked (`type` absent or `agent`).
    Agent,
    EnvVar(Option<String>),
    Terminal(Vec<String>),
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthMethod {
    id: String,
    name: String,
    description: Option<String>,
    kind: AuthKind,
}

impl AuthMethod {
    fn to_offered(&self) -> OfferedAuthMethod {
        let (kind, terminal_args, env_var) = match &self.kind {
            AuthKind::Agent => (OfferedAuthKind::Agent, Vec::new(), None),
            AuthKind::EnvVar(var) => (OfferedAuthKind::EnvVar, Vec::new(), var.clone()),
            AuthKind::Terminal(args) => (OfferedAuthKind::Terminal, args.clone(), None),
            AuthKind::Other => (OfferedAuthKind::Other, Vec::new(), None),
        };
        OfferedAuthMethod {
            id: self.id.clone(),
            name: self.name.clone(),
            description: self.description.clone(),
            kind,
            terminal_args,
            env_var,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum PendingSessionOpen {
    New {
        root: String,
        model: Option<ModelId>,
    },
    Resume {
        external_session_id: ExternalId,
        root: String,
        model: Option<ModelId>,
    },
    Load {
        external_session_id: ExternalId,
    },
}

#[derive(Debug, Default)]
pub(super) struct SignIn {
    methods: Vec<AuthMethod>,
    logout_supported: bool,
    attempted: bool,
    pending_open: Option<PendingSessionOpen>,
}

impl SignIn {
    pub(super) fn remember_open(&mut self, open: PendingSessionOpen) {
        self.pending_open = Some(open);
    }

    pub(super) fn accept_initialize(&mut self, response: &Value) {
        self.methods = parse_raw_methods(response);
        self.logout_supported = response
            .pointer("/result/agentCapabilities/auth/logout")
            .is_some_and(Value::is_object);
    }

    /// Auto-authenticates only when **exactly one** no-input `AuthKind::Agent`
    /// method is offered; when multiple agent methods exist, Sage never guesses.
    fn no_input_method(&self) -> Option<&AuthMethod> {
        if self.attempted {
            return None;
        }
        let mut agent_methods = self
            .methods
            .iter()
            .filter(|method| method.kind == AuthKind::Agent);
        let first = agent_methods.next()?;
        agent_methods.next().is_none().then_some(first)
    }

    pub(super) fn offered_methods(&self) -> Vec<OfferedAuthMethod> {
        self.methods.iter().map(AuthMethod::to_offered).collect()
    }

    #[cfg(test)]
    pub(super) fn logout_supported(&self) -> bool {
        self.logout_supported
    }

    pub(super) fn notice(&self, label: &str) -> String {
        let mut notice = if self.methods.is_empty() {
            format!("{label} needs sign-in and offered no sign-in method.")
        } else {
            let offered = self
                .methods
                .iter()
                .map(|method| describe(method, self.attempted))
                .collect::<Vec<_>>()
                .join("; ");
            format!("{label} needs sign-in. It offers: {offered}.")
        };
        if notice.chars().count() > NOTICE_CHARS {
            notice = notice.chars().take(NOTICE_CHARS - 1).collect();
            notice.push('…');
        }
        notice
    }
}

/// After Sage tried a no-input method and the agent still refused, that
/// method is no longer described as one Sage completes.
fn describe(method: &AuthMethod, attempted: bool) -> String {
    match &method.kind {
        AuthKind::Agent if attempted => format!(
            "{} (Sage tried it and the agent did not accept it; sign in outside Sage)",
            method.name
        ),
        AuthKind::Agent => format!("{} (Sage signs in for you)", method.name),
        AuthKind::EnvVar(Some(name)) => format!(
            "{} (set {name} and add it to the agent's passed-through variables)",
            method.name
        ),
        AuthKind::EnvVar(None) => format!("{} (an environment variable)", method.name),
        AuthKind::Terminal(args) if args.is_empty() => {
            format!("{} (run the agent in a terminal)", method.name)
        }
        AuthKind::Terminal(args) => format!(
            "{} (run the agent in a terminal with {})",
            method.name,
            args.join(" ")
        ),
        AuthKind::Other => method.name.clone(),
    }
}

pub(crate) fn parse_auth_methods(response: &Value) -> Vec<OfferedAuthMethod> {
    parse_raw_methods(response)
        .iter()
        .map(AuthMethod::to_offered)
        .collect()
}

fn parse_raw_methods(response: &Value) -> Vec<AuthMethod> {
    response
        .pointer("/result/authMethods")
        .and_then(Value::as_array)
        .map(|methods| {
            methods
                .iter()
                .take(MAX_METHODS)
                .filter_map(auth_method)
                .collect()
        })
        .unwrap_or_default()
}

fn auth_method(value: &Value) -> Option<AuthMethod> {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| bounded(text))
            .map(str::to_owned)
    };
    let description = value
        .get("description")
        .and_then(Value::as_str)
        .and_then(bounded_description);
    let kind = match value.get("type").and_then(Value::as_str) {
        None | Some("agent") => AuthKind::Agent,
        Some("env_var") => AuthKind::EnvVar(text("varName").or_else(|| {
            value
                .pointer("/vars/0/name")
                .and_then(Value::as_str)
                .filter(|text| bounded(text))
                .map(str::to_owned)
        })),
        Some("terminal") => AuthKind::Terminal(
            value
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .take(MAX_TERMINAL_ARGS)
                        .filter_map(Value::as_str)
                        .filter(|arg| bounded(arg))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
        ),
        Some(_) => AuthKind::Other,
    };
    Some(AuthMethod {
        id: text("id")?,
        name: text("name")?,
        description,
        kind,
    })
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
    if trimmed.chars().count() <= MAX_DESC_CHARS {
        return Some(trimmed.to_owned());
    }
    let mut clipped: String = trimmed.chars().take(MAX_DESC_CHARS - 1).collect();
    clipped.push('…');
    Some(clipped)
}

impl StandardAcpRuntime {
    pub(super) fn sign_in_required(&mut self) -> Result<AdapterBatch, AdapterRuntimeError> {
        if let Some(method_id) = self.sign_in.no_input_method().map(|m| m.id.clone()) {
            self.sign_in.attempted = true;
            let id = self.next_request_id.saturating_add(1);
            let egress = self.reserve(
                PendingRequest::Authenticate,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "authenticate",
                    "params": {"methodId": method_id}
                }),
            )?;
            return AdapterBatch::new(Vec::new(), vec![egress]);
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
        let open = self
            .sign_in
            .pending_open
            .clone()
            .ok_or(AdapterRuntimeError::Frame)?;
        self.handshake
            .reopen_session_as(self.next_request_id.saturating_add(1))
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let egress = match open {
            PendingSessionOpen::New { root, model } => self.new_session_cmd(root, model)?,
            PendingSessionOpen::Resume {
                external_session_id,
                root,
                model,
            } => self.resume_session_cmd(external_session_id, root, model)?,
            PendingSessionOpen::Load {
                external_session_id,
            } => self.load_session_cmd(external_session_id)?,
        };
        AdapterBatch::new(Vec::new(), vec![egress])
    }

    fn refuse_sign_in(&mut self) -> Result<AdapterBatch, AdapterRuntimeError> {
        let notice = self.sign_in.notice(self.profile.agent_label);
        let offered = self.sign_in.offered_methods();
        self.source.record_sign_in(&notice);
        self.source.record_sign_in_methods(offered.clone());
        self.refusal_detail = RefusalDetail::with_auth_methods(
            Some(&notice),
            Some(self.profile.remediation),
            offered,
        );
        Err(AdapterRuntimeError::SignInRequired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sign_in(methods: Value) -> SignIn {
        let mut sign_in = SignIn::default();
        sign_in.accept_initialize(&json!({"id": 1, "result": {"authMethods": methods}}));
        sign_in
    }

    #[test]
    fn only_a_method_without_input_is_authenticated_and_only_once() {
        let mut offered = sign_in(json!([
            {"id": "term", "name": "Terminal login", "type": "terminal", "args": ["--login"]},
            {"id": "oauth", "name": "Browser"}
        ]));
        assert_eq!(
            offered.no_input_method().map(|m| m.id.as_str()),
            Some("oauth")
        );
        offered.attempted = true;
        assert!(offered.no_input_method().is_none());
        let input_only = sign_in(json!([
            {"id": "key", "name": "API key", "type": "env_var", "varName": "AGENT_KEY"}
        ]));
        assert!(input_only.no_input_method().is_none());
    }

    #[test]
    fn the_notice_names_each_method_and_what_it_needs() {
        let offered = sign_in(json!([
            {"id": "term", "name": "Terminal login", "type": "terminal", "args": ["auth", "login"]},
            {"id": "key", "name": "API key", "type": "env_var", "varName": "AGENT_KEY"}
        ]));
        assert_eq!(
            offered.notice("My agent"),
            "My agent needs sign-in. It offers: Terminal login (run the agent in a terminal with auth login); API key (set AGENT_KEY and add it to the agent's passed-through variables)."
        );
        assert_eq!(
            sign_in(json!([])).notice("My agent"),
            "My agent needs sign-in and offered no sign-in method."
        );
    }

    #[test]
    fn a_tried_method_is_no_longer_offered_as_one_sage_completes() {
        let mut offered = sign_in(json!([{"id": "oauth", "name": "Browser"}]));
        assert_eq!(
            offered.notice("My agent"),
            "My agent needs sign-in. It offers: Browser (Sage signs in for you)."
        );
        offered.attempted = true;
        let notice = offered.notice("My agent");
        assert!(!notice.contains("Sage signs in for you"), "{notice}");
        assert_eq!(
            notice,
            "My agent needs sign-in. It offers: Browser (Sage tried it and the agent did not accept it; sign in outside Sage)."
        );
    }

    #[test]
    fn methods_are_bounded_and_unprintable_text_is_dropped() {
        let many: Vec<Value> = (0..20)
            .map(|index| json!({"id": format!("m{index}"), "name": format!("Method {index}")}))
            .collect();
        assert_eq!(sign_in(Value::Array(many)).methods.len(), MAX_METHODS);
        let hostile = sign_in(json!([
            {"id": "a", "name": "line\nbreak"},
            {"id": "b", "name": "x".repeat(65)},
            {"id": "c", "name": "Fine"}
        ]));
        assert_eq!(hostile.methods.len(), 1);
        let long = sign_in(Value::Array(
            (0..8)
                .map(|index| json!({"id": format!("m{index}"), "name": "n".repeat(64), "type": "terminal", "args": ["a".repeat(64)]}))
                .collect(),
        ));
        assert!(long.notice("Agent").chars().count() <= NOTICE_CHARS);
    }

    #[test]
    fn multiple_agent_methods_are_never_auto_picked_and_descriptions_stay_bounded() {
        let long_desc = "Authenticate with Vertex AI Application Default Credentials (GOOGLE_CLOUD_PROJECT & GOOGLE_CLOUD_LOCATION required for enterprise workspaces).";
        assert!(long_desc.chars().count() > MAX_FIELD_CHARS);
        assert!(long_desc.chars().count() <= MAX_DESC_CHARS);
        let mut offered = SignIn::default();
        offered.accept_initialize(&json!({
            "id": 1,
            "result": {
                "agentCapabilities": { "auth": { "logout": {} } },
                "authMethods": [
                    {"id": "oauth-personal", "name": "Google Account", "description": "Sign in with a personal Google account."},
                    {"id": "oauth-business", "name": "Gemini Enterprise", "description": "Sign in with a workspace account."},
                    {"id": "gemini-api-key", "name": "Gemini API Key", "description": "Use GEMINI_API_KEY."},
                    {"id": "agent-platform", "name": "Vertex AI ADC", "description": long_desc},
                    {"id": "terminal-login", "name": "Terminal Login", "type": "terminal", "args": ["--login"], "description": "x".repeat(250)}
                ]
            }
        }));
        assert!(offered.logout_supported());
        assert!(
            offered.no_input_method().is_none(),
            "must never auto-pick when multiple AuthKind::Agent methods are advertised"
        );
        let methods = offered.offered_methods();
        assert_eq!(methods.len(), 5);
        assert_eq!(methods[3].description.as_deref(), Some(long_desc));
        assert_eq!(
            methods[4].description.as_ref().unwrap().chars().count(),
            MAX_DESC_CHARS
        );
        assert_eq!(methods[4].kind, OfferedAuthKind::Terminal);
        assert_eq!(methods[4].terminal_args, ["--login"]);
    }
}
