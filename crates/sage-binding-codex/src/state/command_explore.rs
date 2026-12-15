use serde_json::{Map, Value};

use crate::incoming::sanitize_hiding_paths;
use sage_acp_core::reply_text;

const MAX_ACTIONS: usize = 8;
const PHRASE_CHARS: usize = 120;
const LABEL_CHARS: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommandExplore {
    Read(Option<String>),
    Search(String),
    List(String),
}

impl CommandExplore {
    pub(crate) fn retained_bytes(&self) -> usize {
        match self {
            Self::Read(name) => name.as_ref().map_or(0, String::len),
            Self::Search(label) | Self::List(label) => label.len(),
        }
    }
}

pub(crate) fn unwrapped_command(actions: &Value) -> Option<&str> {
    let actions = actions.as_array()?;
    if actions.len() != 1 {
        return None;
    }
    actions[0]
        .as_object()?
        .get("command")?
        .as_str()
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty() && !cmd.contains('\0'))
}

pub(crate) fn classify(actions: &Value, item_command: Option<&str>) -> Option<CommandExplore> {
    let raw_item_cmd = item_command.map(str::trim).filter(|cmd| !cmd.is_empty());
    if raw_item_cmd.is_some_and(sage_acp_core::shell_command_may_mutate) {
        return None;
    }
    let actions = actions.as_array()?;
    if actions.is_empty() || actions.len() > MAX_ACTIONS {
        return None;
    }
    let mut phrases = Vec::new();
    let mut has_search = false;
    let mut has_list = false;
    let mut name = None;
    for action in actions {
        let action = action.as_object()?;
        let action_cmd = action
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty());
        // Fail closed when neither item nor action carries a verifiable read-only command (`V2`).
        let verified_cmd = action_cmd.or(raw_item_cmd)?;
        if sage_acp_core::shell_command_may_mutate(verified_cmd) {
            return None;
        }
        match action.get("type")?.as_str()? {
            "read" => name = action.get("name").and_then(Value::as_str).and_then(display),
            "search" => {
                has_search = true;
                phrases.push(phrase(
                    action,
                    match action
                        .get("query")
                        .and_then(Value::as_str)
                        .and_then(display_query)
                    {
                        Some(query) => format!("Search {query}"),
                        None => "Search files".to_owned(),
                    },
                ));
            }
            "listFiles" => {
                has_list = true;
                phrases.push(phrase(action, "List files".to_owned()));
            }
            "unknown" if actions.len() == 1 => {
                let cmd = action.get("command").and_then(Value::as_str)?;
                return classify_unknown_command(cmd);
            }
            _ => return None,
        }
    }
    if phrases.is_empty() {
        return Some(CommandExplore::Read(name.filter(|_| actions.len() == 1)));
    }
    let label: String = phrases.join(", ").chars().take(LABEL_CHARS).collect();
    if has_list && !has_search {
        Some(CommandExplore::List(label))
    } else {
        Some(CommandExplore::Search(label))
    }
}

fn classify_unknown_command(raw: &str) -> Option<CommandExplore> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || sage_acp_core::shell_command_may_mutate(trimmed) {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("select-string")
        || starts_with_word(&lower, "rg")
        || starts_with_word(&lower, "grep")
    {
        let label = extract_search_pattern(trimmed)
            .and_then(|pat| display_query(&pat))
            .map_or_else(|| "Search files".to_owned(), |q| format!("Search {q}"));
        return Some(CommandExplore::Search(label));
    }
    if starts_with_word(&lower, "get-content") && !lower.contains('|') {
        let target = extract_powershell_path(trimmed).and_then(|p| display(&p));
        return Some(CommandExplore::Read(target));
    }
    if starts_with_word(&lower, "get-childitem")
        || starts_with_word(&lower, "ls")
        || starts_with_word(&lower, "dir")
    {
        return Some(CommandExplore::List("List files".to_owned()));
    }
    None
}

fn starts_with_word(lower: &str, word: &str) -> bool {
    lower == word
        || lower
            .strip_prefix(word)
            .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn extract_search_pattern(cmd: &str) -> Option<String> {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    for pair in tokens.windows(2) {
        if pair[0].eq_ignore_ascii_case("-pattern") || pair[0] == "-e" {
            let clean = pair[1].trim_matches(['\'', '"']);
            if !clean.is_empty() {
                return Some(clean.to_owned());
            }
        }
    }
    None
}

fn extract_powershell_path(cmd: &str) -> Option<String> {
    let tokens: Vec<&str> = cmd.split_whitespace().collect();
    let mut i = 1;
    while i < tokens.len() {
        let tok = tokens[i];
        if tok.eq_ignore_ascii_case("-literalpath") || tok.eq_ignore_ascii_case("-path") {
            let next = tokens.get(i + 1)?;
            let clean = next
                .trim_matches(['\'', '"'])
                .trim_start_matches(".\\")
                .trim_start_matches("./");
            return (!clean.is_empty()).then(|| clean.to_owned());
        }
        if tok.starts_with('-') {
            i += 1;
            continue;
        }
        let clean = tok
            .trim_matches(['\'', '"'])
            .trim_start_matches(".\\")
            .trim_start_matches("./");
        if !clean.is_empty() {
            return Some(clean.to_owned());
        }
        i += 1;
    }
    None
}

fn phrase(action: &Map<String, Value>, verb: String) -> String {
    let path = action
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.starts_with(['/', '\\', '~']) && !path.contains(':'))
        .and_then(display);
    match path {
        Some(path) => format!("{verb} in {path}"),
        None => verb,
    }
}

fn display_query(value: &str) -> Option<String> {
    if value.contains('\0') {
        return None;
    }
    let flat: String = value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(PHRASE_CHARS)
        .collect();
    let shown = reply_text(flat.trim());
    let shown = shown.trim();
    (!shown.is_empty()).then(|| shown.to_owned())
}

fn display(value: &str) -> Option<String> {
    if value.contains('\0') {
        return None;
    }
    let flat: String = value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(PHRASE_CHARS)
        .collect();
    let shown = sanitize_hiding_paths(flat.trim());
    let shown = shown.trim();
    (!shown.is_empty()).then(|| shown.to_owned())
}
