//! Codex's always-allow choices for one approval request: its session
//! approval cache (`acceptForSession`) and, for a command, the exec-policy
//! amendment Codex proposed (`acceptWithExecpolicyAmendment`). Each is
//! offered only when the request's own data admits it.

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
    /// Codex's session-scoped approval cache.
    Session,
    /// The command prefix rule Codex proposed, applied to its exec policy.
    ExecPolicy(Vec<String>),
}

impl CodexAlways {
    fn id(&self) -> &'static str {
        match self {
            Self::Session => SESSION_ID,
            Self::ExecPolicy(_) => POLICY_ID,
        }
    }

    /// The `decision` Codex is answered with.
    pub(crate) fn decision(&self) -> Value {
        match self {
            Self::Session => json!("acceptForSession"),
            Self::ExecPolicy(tokens) => json!({AMENDMENT: {"execpolicy_amendment": tokens}}),
        }
    }
}

/// The always-allow choices this request offers, in Codex's order.
pub(crate) fn choices(method: &str, params: &Map<String, Value>) -> Vec<CodexAlways> {
    if method == FILE_CHANGE {
        return vec![CodexAlways::Session];
    }
    if method != COMMAND {
        return Vec::new();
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

/// The card's label for each choice, named from Codex's own data.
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
                CodexAlways::Session => "Yes, and don't ask again this session".to_owned(),
                // The proposed prefix is command text, which a card never
                // shows (it may hold secrets), so the label names the rule.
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

/// The choice the user's scope names; no scope takes Codex's first.
pub(crate) fn chosen<'a>(
    choices: &'a [CodexAlways],
    scope: Option<&str>,
) -> Option<&'a CodexAlways> {
    match scope {
        None => choices.first(),
        Some(scope) => choices.iter().find(|choice| choice.id() == scope),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};

    use super::{CodexAlways, choices, chosen, scopes};

    fn params(value: Value) -> Map<String, Value> {
        value.as_object().expect("object").clone()
    }

    #[test]
    fn a_proposed_amendment_is_offered_beside_the_session_cache() {
        let request = params(json!({
            "proposedExecpolicyAmendment": ["cargo", "test"],
        }));
        let offered = choices("item/commandExecution/requestApproval", &request);
        assert_eq!(
            offered,
            [
                CodexAlways::Session,
                CodexAlways::ExecPolicy(vec!["cargo".into(), "test".into()])
            ]
        );
        let labels = scopes("item/commandExecution/requestApproval", &offered);
        let labels: Vec<_> = labels
            .as_slice()
            .iter()
            .map(|scope| (scope.id.as_str(), scope.label.as_str()))
            .collect();
        assert_eq!(
            labels,
            [
                ("session", "Yes, and don't ask again this session"),
                (
                    "execpolicy",
                    "Yes, and always allow commands that start like this one"
                ),
            ]
        );
        assert_eq!(
            chosen(&offered, Some("execpolicy")).map(CodexAlways::decision),
            Some(
                json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["cargo", "test"]}})
            )
        );
        assert_eq!(
            chosen(&offered, None).map(CodexAlways::decision),
            Some(json!("acceptForSession"))
        );
        assert_eq!(chosen(&offered, Some("everywhere")), None);
    }

    #[test]
    fn only_the_decisions_codex_lists_are_offered() {
        let only_amendment = params(json!({
            "availableDecisions": ["accept", {"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["ls"]}}, "decline"],
            "proposedExecpolicyAmendment": ["ls"],
        }));
        assert_eq!(
            choices("item/commandExecution/requestApproval", &only_amendment),
            [CodexAlways::ExecPolicy(vec!["ls".into()])]
        );
        let neither = params(json!({
            "availableDecisions": ["accept", "decline"],
            "proposedExecpolicyAmendment": ["ls"],
        }));
        assert!(choices("item/commandExecution/requestApproval", &neither).is_empty());
        let malformed = params(json!({"proposedExecpolicyAmendment": ["", "x"]}));
        assert_eq!(
            choices("item/commandExecution/requestApproval", &malformed),
            [CodexAlways::Session]
        );
        assert!(choices("item/permissions/requestApproval", &malformed).is_empty());
    }
}
