use serde::{Deserialize, Serialize};

use sage_acp_protocol::{contract::RequiredText, intent::CapabilitySnapshotV1};

pub const REVIEW_ACCESS_REFUSED: &str = "This review was not started because the agent's access still differs from this chat's. Send a message first, then ask for the review again.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionAction {
    Compact {},
    Review { target: ReviewTarget },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReviewTarget {
    UncommittedChanges {},
    BaseBranch { branch: Branch },
    Commit { sha: Sha },
    Custom { instructions: Instructions },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Branch(String);

impl Branch {
    pub fn new(value: &str) -> Option<Self> {
        (!value.is_empty()
            && value.len() <= 256
            && !value.starts_with(['-', '.', '/'])
            && !value.contains("..")
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._/@+-".contains(&b)))
        .then(|| Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Sha(String);

impl Sha {
    pub fn new(value: &str) -> Option<Self> {
        ((4..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| Self(value.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Instructions(RequiredText<16384>);

impl Instructions {
    pub fn new(value: &str) -> Option<Self> {
        if value.trim() != value || named_target(value).is_some() {
            return None;
        }
        RequiredText::new("instructions", value).ok().map(Self)
    }
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

macro_rules! deserialize_checked {
    ($($name:ident: $what:literal),*) => {$(
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::new(&value).ok_or_else(|| serde::de::Error::custom($what))
            }
        }
    )*};
}
deserialize_checked!(Branch: "not a branch name", Sha: "not a commit id",
    Instructions: "not review instructions");

fn named_target(input: &str) -> Option<ReviewTarget> {
    match input.split_whitespace().collect::<Vec<_>>().as_slice() {
        ["base", branch] => Branch::new(branch).map(|branch| ReviewTarget::BaseBranch { branch }),
        ["commit", sha] => Sha::new(sha).map(|sha| ReviewTarget::Commit { sha }),
        _ => None,
    }
}

pub(crate) const COMMAND_NAMES: [&str; 2] = ["compact", "review"];

impl SessionAction {
    pub fn admitted_by(&self, capabilities: &CapabilitySnapshotV1) -> bool {
        match self {
            Self::Compact {} => capabilities.native_session_compact,
            Self::Review { .. } => capabilities.native_review,
        }
    }

    pub fn prompt_text(&self) -> String {
        match self {
            Self::Compact {} => "/compact".to_owned(),
            Self::Review { target } => match target {
                ReviewTarget::UncommittedChanges {} => "/review".to_owned(),
                ReviewTarget::BaseBranch { branch } => format!("/review base {}", branch.as_str()),
                ReviewTarget::Commit { sha } => format!("/review commit {}", sha.as_str()),
                ReviewTarget::Custom { instructions } => {
                    format!("/review {}", instructions.as_str())
                }
            },
        }
    }

    pub fn from_command(name: &str, input: Option<&str>) -> Option<Self> {
        let input = input.map(str::trim).filter(|input| !input.is_empty());
        match (name, input) {
            ("compact", None) => Some(Self::Compact {}),
            ("review", None) => Some(Self::Review {
                target: ReviewTarget::UncommittedChanges {},
            }),
            ("review", Some(input)) => Some(Self::Review {
                target: match named_target(input) {
                    Some(target) => target,
                    None => ReviewTarget::Custom {
                        instructions: Instructions::new(input)?,
                    },
                },
            }),
            _ => None,
        }
    }
}
