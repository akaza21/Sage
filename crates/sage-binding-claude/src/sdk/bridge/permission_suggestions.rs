use serde_json::{Value, json};

use super::PermissionChoice;
use sage_acp_core::sanitize_permission_command_with_roots;
use sage_acp_protocol::intent::PermissionOptionKind;
use sage_core::text::clip_utf8;

pub(super) const ALLOW_ONCE: &str = "allow_once";
pub(super) const ANSWER: &str = "answer";
pub(super) const ALLOW_EDITS: &str = "allow-always-accept-edits";
pub(super) const REJECT: &str = "reject";
pub(super) const ALLOW_INTO: &str = "allow-always-";

const SESSION: &str = "session";
const DESTINATIONS: [(&str, &str); 2] = [
    (SESSION, "this session"),
    ("localSettings", "in this project"),
];
const RULE_NAME_BYTES: usize = 64;
const PAIRED_RULE_NAME_BYTES: usize = 35;
const ALL_RULE_NAMES_BYTES: usize = 80;

pub(super) const EXIT_PLAN: [(&str, PermissionOptionKind, &str, &str); 2] = [
    (
        "exit-plan-default",
        PermissionOptionKind::AllowOnce,
        "Start, ask before edits",
        "default",
    ),
    (
        "exit-plan-accept-edits",
        PermissionOptionKind::AllowAlways,
        "Start, auto-accept edits",
        "acceptEdits",
    ),
];

pub(super) const DECLINED: &str = "The user declined this tool use.";
const USER_REPLIED: &str = "The user doesn't want to proceed with this tool use. \
The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). \
To tell you how to proceed, the user said:\n";
pub(super) const KEEP_PLANNING: &str =
    "The user chose to keep planning. Stop and wait for the user to say what to change.";

pub(super) fn opt_text(request: &Value, key: &str) -> Option<String> {
    request
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

pub(super) fn always_option_ids(suggestions: Option<&Value>) -> Vec<String> {
    let Some(rules) = suggestions
        .and_then(Value::as_array)
        .filter(|r| !r.is_empty())
    else {
        return Vec::new();
    };
    let accepts_edits = rules.iter().any(|rule| rule["type"] == "setMode");
    always_options(rules, accepts_edits)
        .into_iter()
        .map(|opt| opt.id)
        .collect()
}

pub(super) fn always_options(rules: &[Value], accepts_edits: bool) -> Vec<PermissionChoice> {
    if accepts_edits {
        return vec![PermissionChoice {
            id: ALLOW_EDITS.to_owned(),
            label: "Yes, and accept edits for this turn".to_owned(),
            kind: PermissionOptionKind::AllowAlways,
        }];
    }
    DESTINATIONS
        .iter()
        .filter(|(destination, _)| {
            *destination == SESSION || rules.iter().any(|rule| rule["destination"] == *destination)
        })
        .map(|(destination, name)| PermissionChoice {
            id: format!("{ALLOW_INTO}{destination}"),
            label: match saved_rules(&rules_for(rules, destination)) {
                Some(saved) => format!("Yes, and don't ask again for {saved} {name}"),
                None => format!("Yes, and don't ask again {name}"),
            },
            kind: PermissionOptionKind::AllowAlways,
        })
        .collect()
}

fn rules_for(rules: &[Value], destination: &str) -> Vec<Value> {
    let kept = rules
        .iter()
        .filter(|rule| rule["destination"] == destination);
    let mut kept: Vec<Value> = kept.cloned().collect();
    if kept.is_empty() && destination == SESSION {
        kept = rules.to_vec();
        for rule in &mut kept {
            rule["destination"] = SESSION.into();
        }
    }
    kept
}

fn saved_rules(rules: &[Value]) -> Option<String> {
    let listed = |rule: &Value, key: &str| rule[key].as_array().cloned().unwrap_or_default();
    let names: Vec<String> = rules
        .iter()
        .flat_map(|rule| {
            let tools = listed(rule, "rules").into_iter().filter_map(|saved| {
                let tool = saved["toolName"].as_str()?.to_owned();
                Some(match saved["ruleContent"].as_str() {
                    Some(content) => format!("{tool}({content})"),
                    None => tool,
                })
            });
            let folders = listed(rule, "directories").into_iter();
            let folders = folders.filter_map(|path| Some(format!("files in {}", path.as_str()?)));
            tools.chain(folders).collect::<Vec<_>>()
        })
        .collect();
    let shown = |name: &String| {
        sanitize_permission_command_with_roots(name, &[]).map_or_else(
            |_| "a hidden rule".to_owned(),
            |rule| rule.as_str().replace('\n', " "),
        )
    };
    let cut = |name: &String, limit| {
        let name = shown(name);
        let cut = clip_utf8(&name, limit);
        let more = if cut.len() < name.len() { "…" } else { "" };
        format!("{cut}{more}")
    };
    let all = names.iter().map(shown).collect::<Vec<_>>().join(" and ");
    Some(match names.as_slice() {
        [] => return None,
        [only] => cut(only, RULE_NAME_BYTES),
        _ if all.len() <= ALL_RULE_NAMES_BYTES => all,
        [first, second] => [first, second]
            .map(|name| cut(name, PAIRED_RULE_NAME_BYTES))
            .join(" and "),
        [first, others @ ..] => {
            format!("{} and {} more", cut(first, RULE_NAME_BYTES), others.len())
        }
    })
}

pub(super) fn admitted_suggestions(rules: &[Value]) -> Vec<Value> {
    rules
        .iter()
        .filter(|rule| rule["type"] != "setMode" || rule["mode"] == "acceptEdits")
        .cloned()
        .collect()
}

pub(super) fn permission_response_payload(
    input: Value,
    suggestions: Option<Value>,
    plan_exit: bool,
    selected: Option<&str>,
    reason: Option<&str>,
) -> Value {
    match selected {
        Some(ALLOW_ONCE) => json!({"behavior": "allow", "updatedInput": input}),
        Some(ALLOW_EDITS) => {
            let mut rules = suggestions.unwrap_or_else(|| json!([]));
            if let Some(rules) = rules.as_array_mut() {
                rules.retain(|rule| rule["destination"] == SESSION);
            }
            json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": rules})
        }
        Some(option) if option.starts_with(ALLOW_INTO) => {
            let destination = &option[ALLOW_INTO.len()..];
            let rules = suggestions.as_ref().and_then(Value::as_array);
            let rules = rules_for(rules.map_or(&[], Vec::as_slice), destination);
            if rules.is_empty() {
                deny(DECLINED)
            } else {
                json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": rules})
            }
        }
        Some(option) => match EXIT_PLAN.iter().find(|(id, ..)| *id == option) {
            Some((.., mode)) => json!({
                "behavior": "allow",
                "updatedInput": input,
                "updatedPermissions": [{"type": "setMode", "mode": mode, "destination": "session"}],
            }),
            None => deny(DECLINED),
        },
        None => refuse(reason, if plan_exit { KEEP_PLANNING } else { DECLINED }),
    }
}

pub(super) fn refuse(reply: Option<&str>, unexplained: &str) -> Value {
    match reply {
        Some(reply) => deny(&format!("{USER_REPLIED}{reply}")),
        None => deny(unexplained),
    }
}

pub(super) fn deny(message: &str) -> Value {
    json!({"behavior": "deny", "message": message})
}

pub(super) fn decision(request_id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}
