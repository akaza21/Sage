use serde_json::{Value, json};

use super::AlwaysChoice;
use sage_acp_core::{MessageFields, sanitize_permission_command_with_roots};
use sage_core::text::clip_utf8;

pub(super) const ALLOW_ONCE: &str = "allow_once";
pub(in crate::sdk) const ANSWER: &str = "answer";
pub(super) const ALLOW_EDITS: &str = "allow-always-accept-edits";
const ALLOW_INTO: &str = "allow-always-";

const SESSION: &str = "session";
const DESTINATIONS: [(&str, &str); 2] = [
    (SESSION, "this session"),
    ("localSettings", "in this project"),
];
const RULE_NAME_BYTES: usize = 64;
const PAIRED_RULE_NAME_BYTES: usize = 35;
const ALL_RULE_NAMES_BYTES: usize = 80;

pub(super) const EXIT_PLAN: [(&str, &str, &str); 2] = [
    ("exit-plan-default", "Start, ask before edits", "default"),
    (
        "exit-plan-accept-edits",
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
        .text(key)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

pub(super) fn always_options(rules: &[Value]) -> Vec<AlwaysChoice> {
    if rules.is_empty() {
        return Vec::new();
    }
    if rules.iter().any(|rule| rule["type"] == "setMode") {
        return vec![AlwaysChoice {
            id: ALLOW_EDITS.to_owned(),
            label: "Yes, and accept edits for this turn".to_owned(),
        }];
    }
    DESTINATIONS
        .iter()
        .filter(|(destination, _)| {
            *destination == SESSION || rules.iter().any(|rule| rule["destination"] == *destination)
        })
        .map(|(destination, name)| AlwaysChoice {
            id: format!("{ALLOW_INTO}{destination}"),
            label: match saved_rules(&rules_for(rules, destination)) {
                Some(saved) => format!("Yes, and don't ask again for {saved} {name}"),
                None => format!("Yes, and don't ask again {name}"),
            },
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

pub(super) fn saved_for(rules: &[Value], option: &str) -> Vec<Value> {
    if option == ALLOW_EDITS {
        let session = rules.iter().filter(|rule| rule["destination"] == SESSION);
        return session.cloned().collect();
    }
    let destination = option.strip_prefix(ALLOW_INTO).unwrap_or_default();
    rules_for(rules, destination)
}

pub(super) fn allow_updating(input: &Value, permissions: Value) -> Value {
    json!({"behavior": "allow", "updatedInput": input, "updatedPermissions": permissions})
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
