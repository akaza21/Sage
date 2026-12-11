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
}

impl CommandExplore {
    pub(crate) fn retained_bytes(&self) -> usize {
        match self {
            Self::Read(name) => name.as_ref().map_or(0, String::len),
            Self::Search(label) => label.len(),
        }
    }
}

pub(crate) fn classify(actions: &Value) -> Option<CommandExplore> {
    let actions = actions.as_array()?;
    if actions.is_empty() || actions.len() > MAX_ACTIONS {
        return None;
    }
    let mut phrases = Vec::new();
    let mut name = None;
    for action in actions {
        let action = action.as_object()?;
        match action.get("type")?.as_str()? {
            "read" => name = action.get("name").and_then(Value::as_str).and_then(display),
            "search" => phrases.push(phrase(
                action,
                match action
                    .get("query")
                    .and_then(Value::as_str)
                    .and_then(display_query)
                {
                    Some(query) => format!("Search {query}"),
                    None => "Search files".to_owned(),
                },
            )),
            "listFiles" => phrases.push(phrase(action, "List files".to_owned())),
            _ => return None,
        }
    }
    if phrases.is_empty() {
        return Some(CommandExplore::Read(name.filter(|_| actions.len() == 1)));
    }
    let label: String = phrases.join(", ").chars().take(LABEL_CHARS).collect();
    Some(CommandExplore::Search(label))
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
