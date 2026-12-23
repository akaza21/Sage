use serde_json::{Map, Value, json};

use sage_acp_protocol::{
    contract::{BoundedVec, SafeText},
    intent::{ALWAYS_ALLOW_SCOPES_MAX, AlwaysAllowScope},
};

const COMMAND: &str = "item/commandExecution/requestApproval";
const FILE_CHANGE: &str = "item/fileChange/requestApproval";
const AMENDMENT: &str = "acceptWithExecpolicyAmendment";
const AMENDMENT_TOKENS_MAX: usize = 32;
const AMENDMENT_TOKEN_BYTES_MAX: usize = 512;
const SESSION_ID: &str = "session";
const POLICY_ID: &str = "execpolicy";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CodexAlways {
    Session,
    ExecPolicy(Vec<String>),
}

impl CodexAlways {
    fn id(&self) -> &'static str {
        match self {
            Self::Session => SESSION_ID,
            Self::ExecPolicy(_) => POLICY_ID,
        }
    }

    pub(crate) fn decision(&self) -> Value {
        match self {
            Self::Session => json!("acceptForSession"),
            Self::ExecPolicy(tokens) => json!({AMENDMENT: {"execpolicy_amendment": tokens}}),
        }
    }
}

pub(crate) fn choices(method: &str, params: &Map<String, Value>) -> Vec<CodexAlways> {
    if method == FILE_CHANGE {
        return vec![CodexAlways::Session];
    }
    if method != COMMAND {
        return Vec::new();
    }
    if sage_acp_core::CODEX_ASK_NATIVE_APPROVAL_PROVEN {
        return vec![CodexAlways::Session];
    }
    let available = match params.get("availableDecisions") {
        None | Some(Value::Null) => None,
        Some(Value::Array(decisions)) => Some(decisions.as_slice()),
        Some(_) => Some(&[][..]),
    };
    let offers = |wanted: &str| {
        available.is_none_or(|decisions| {
            decisions.iter().any(|decision| {
                decision.as_str() == Some(wanted)
                    || decision
                        .as_object()
                        .is_some_and(|map| map.contains_key(wanted))
            })
        })
    };
    let mut choices = Vec::with_capacity(2);
    if offers("acceptForSession") {
        choices.push(CodexAlways::Session);
    }
    if offers(AMENDMENT)
        && let Some(tokens) = proposed_amendment(params)
    {
        choices.push(CodexAlways::ExecPolicy(tokens));
    }
    choices
}

fn proposed_amendment(params: &Map<String, Value>) -> Option<Vec<String>> {
    let tokens = params.get("proposedExecpolicyAmendment")?.as_array()?;
    if tokens.is_empty() || tokens.len() > AMENDMENT_TOKENS_MAX {
        return None;
    }
    tokens
        .iter()
        .map(|token| {
            token
                .as_str()
                .filter(|token| {
                    !token.is_empty()
                        && token.len() <= AMENDMENT_TOKEN_BYTES_MAX
                        && !token.chars().any(char::is_control)
                })
                .map(str::to_owned)
        })
        .collect()
}

pub(crate) fn scopes(
    method: &str,
    choices: &[CodexAlways],
) -> BoundedVec<AlwaysAllowScope, ALWAYS_ALLOW_SCOPES_MAX> {
    let scopes = choices
        .iter()
        .filter_map(|choice| {
            let label: String = match choice {
                CodexAlways::Session if method == FILE_CHANGE => {
                    "Yes, and don't ask again for these files this session".to_owned()
                }
                CodexAlways::Session => {
                    "Yes, and don't ask again for this command this session".to_owned()
                }
                CodexAlways::ExecPolicy(_) => {
                    "Yes, and always allow commands that start like this one".to_owned()
                }
            };
            Some(AlwaysAllowScope {
                id: SafeText::new("alwaysScopeId", choice.id()).ok()?,
                label: SafeText::new("alwaysScopeLabel", label).ok()?,
            })
        })
        .take(ALWAYS_ALLOW_SCOPES_MAX)
        .collect();
    BoundedVec::new("alwaysAllowScopes", scopes).unwrap_or_default()
}

pub(crate) fn chosen<'a>(
    choices: &'a [CodexAlways],
    scope: Option<&str>,
) -> Option<&'a CodexAlways> {
    match scope {
        None => choices.first(),
        Some(scope) => choices.iter().find(|choice| choice.id() == scope),
    }
}
