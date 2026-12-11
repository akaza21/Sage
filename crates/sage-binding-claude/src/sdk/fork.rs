use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use super::transcript::{is_uuid, last_reply, transcript};

const SEPARATOR: char = '~';

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Fork {
    pub(super) session: String,
    pub(super) source: String,
    pub(super) at: String,
}

impl Fork {
    pub(super) fn before(
        source: &str,
        config: &Path,
        turn: &str,
    ) -> Result<Self, super::TranscriptError> {
        let source = claude_session(source).to_owned();
        let at = super::transcript::resolve_undo(config, &source, turn)?;
        Ok(Self {
            session: uuid::Uuid::new_v4().to_string(),
            source,
            at: at.unwrap_or_default(),
        })
    }
    pub(super) fn id(&self) -> String {
        format!(
            "{}{SEPARATOR}{}{SEPARATOR}{}",
            self.session, self.source, self.at
        )
    }

    pub(super) fn parse(id: &str) -> Option<Self> {
        let mut parts = id.split(SEPARATOR);
        let (session, source, at) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some()
            || ![session, source].into_iter().all(is_uuid)
            || (!at.is_empty() && !is_uuid(at))
        {
            return None;
        }
        Some(Self {
            session: session.to_owned(),
            source: source.to_owned(),
            at: at.to_owned(),
        })
    }

    pub(super) fn of(source: &str, config: &Path) -> Option<Self> {
        let source = claude_session(source).to_owned();
        let at = last_reply(&transcript(config, &source)?)?;
        Some(Self {
            session: uuid::Uuid::new_v4().to_string(),
            source,
            at,
        })
    }

    pub(super) fn copy(&self, config: &Path) -> ForkCopy {
        if std::fs::read_dir(config.join("projects")).is_err() {
            return ForkCopy::Unknown;
        }
        transcript(config, &self.session).map_or(ForkCopy::Pending, ForkCopy::Written)
    }

    pub(super) fn copy_args(&self) -> Vec<OsString> {
        if self.at.is_empty() {
            return vec!["--session-id".into(), self.session.clone().into()];
        }
        [
            "--resume",
            &self.source,
            "--resume-session-at",
            &self.at,
            "--fork-session",
            "--session-id",
            &self.session,
        ]
        .map(OsString::from)
        .into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ForkCopy {
    Pending,
    Written(PathBuf),
    Unknown,
}

pub(super) fn claude_session(id: &str) -> &str {
    id.split(SEPARATOR).next().unwrap_or(id)
}

pub(super) fn config_directory(environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let value = |key: &str| {
        environment
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| PathBuf::from(value))
    };
    value("CLAUDE_CONFIG_DIR")
        .or_else(|| value("HOME").map(|home| home.join(".claude")))
        .or_else(|| value("USERPROFILE").map(|home| home.join(".claude")))
        .filter(|config| config.is_absolute())
}
