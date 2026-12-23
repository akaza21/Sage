use serde_json::{Value, json};

use super::PermissionChoice;
use sage_acp_protocol::intent::PermissionOptionKind;

pub(super) const ALLOW_ONCE: &str = "allow_once";
pub(super) const ANSWER: &str = "answer";
pub(super) const ALLOW_ALWAYS: &str = "allow_always";
pub(super) const ALLOW_EDITS: &str = "allow-always-accept-edits";
pub(super) const REJECT: &str = "reject";
pub(super) const ALLOW_INTO: &str = "allow-always-";

const DESTINATIONS: [(&str, &str); 4] = [
    ("session", "Yes, and don't ask again this session"),
    ("localSettings", "Yes, and don't ask again in this project"),
    (
        "projectSettings",
        "Yes, and don't ask again in this project, for everyone",
    ),
    ("userSettings", "Yes, and don't ask again in any project"),
];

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
    let mut options: Vec<PermissionChoice> = Vec::new();
    for rule in rules {
        let Some((destination, name)) = DESTINATIONS
            .iter()
            .find(|(destination, _)| rule["destination"] == *destination)
        else {
            continue;
        };
        let id = format!("{ALLOW_INTO}{destination}");
        if !options.iter().any(|option| option.id == id) {
            options.push(PermissionChoice {
                id,
                label: (*name).to_owned(),
                kind: PermissionOptionKind::AllowAlways,
            });
        }
    }
    if options.is_empty() {
        options.push(PermissionChoice {
            id: ALLOW_ALWAYS.to_owned(),
            label: "Yes, and don't ask again".to_owned(),
            kind: PermissionOptionKind::AllowAlways,
        });
    }
    options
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
        Some(ALLOW_ALWAYS | ALLOW_EDITS) => json!({
            "behavior": "allow",
            "updatedInput": input,
            "updatedPermissions": suggestions.unwrap_or_else(|| json!([])),
        }),
        Some(option) if option.starts_with(ALLOW_INTO) => {
            let destination = &option[ALLOW_INTO.len()..];
            let rules: Vec<Value> = suggestions
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|rule| rule["destination"] == destination)
                .cloned()
                .collect();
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
