use thiserror::Error;

use crate::contract::ContractError;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SessionConfigError {
    #[error(transparent)]
    Contract(#[from] ContractError),
    #[error("{0}")]
    Json(String),
    #[error("session config byte limit exceeded")]
    ByteLimitExceeded,
    #[error("session config entry limit exceeded")]
    EntryLimitExceeded,
    #[error("select currentValue not advertised")]
    SelectCurrentValueNotAdvertised,
    #[error("select defaultValue not advertised")]
    SelectDefaultValueNotAdvertised,
    #[error("session mode not advertised")]
    ModeNotAdvertised,
    #[error("session config ID not advertised")]
    ConfigIdNotAdvertised,
    #[error("session config value not advertised")]
    ValueNotAdvertised,
    #[error("duplicate session config ID")]
    DuplicateConfigId,
    #[error("select options must be an array")]
    SelectOptionsNotArray,
    #[error("group options must be an array")]
    GroupOptionsNotArray,
    #[error("mixed or malformed config choice groups")]
    MalformedChoiceGroups,
    #[error("nested config groups are unsupported")]
    NestedChoiceGroupsUnsupported,
    #[error("expected boolean currentValue for boolean config")]
    ExpectedBooleanCurrentValue,
}

impl From<serde_json::Error> for SessionConfigError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error.to_string())
    }
}
