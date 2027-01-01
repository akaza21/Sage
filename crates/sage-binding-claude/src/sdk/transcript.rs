use std::{
    collections::HashMap,
    io::{BufRead, Read},
    path::{Path, PathBuf},
};

use serde::Deserialize;
use uuid::Uuid;

const MAX_HOPS: usize = 16;

pub(super) const MAX_ENTRIES: usize = 200_000;
pub(super) const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    #[error("Cannot undo: the Claude transcript cannot be read.")]
    Unreadable,
    #[error("Cannot undo: a Claude transcript entry exceeds the 8 MiB limit.")]
    LineLimit,
    #[error("Cannot undo: the Claude transcript exceeds the 64 MiB limit.")]
    ByteLimit,
    #[error("Cannot undo: the Claude transcript exceeds the 200,000 entry limit.")]
    EntryLimit,
    #[error("Cannot undo: the Claude transcript parent chain cannot be resolved.")]
    ParentChain,
}

#[derive(Deserialize)]
struct Entry<'a> {
    #[serde(rename = "type", default)]
    kind: Option<&'a str>,
    #[serde(default)]
    uuid: Option<&'a str>,
    #[serde(rename = "parentUuid", default)]
    parent: Parent,
    #[serde(rename = "isSidechain", default)]
    sidechain: Option<bool>,
}

#[derive(Clone, Copy, Default)]
enum Parent {
    #[default]
    Missing,
    Root,
    Id(Uuid),
    Invalid,
}

impl<'de> Deserialize<'de> for Parent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Option::<&str>::deserialize(deserializer)? {
            None => Self::Root,
            Some(value) => parse_uuid(value).map_or(Self::Invalid, Self::Id),
        })
    }
}

impl Entry<'_> {
    fn id(&self) -> Option<Uuid> {
        self.uuid.and_then(parse_uuid)
    }

    fn is_main_reply(&self) -> bool {
        self.kind == Some("assistant") && self.sidechain != Some(true)
    }
}

pub(super) fn transcript(config: &Path, session: &str) -> Option<PathBuf> {
    if !is_uuid(session) {
        return None;
    }
    let name = format!("{session}.jsonl");
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .take(MAX_ENTRIES)
        .filter_map(Result::ok)
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}

pub(super) fn is_uuid(value: &str) -> bool {
    parse_uuid(value).is_some()
}

fn parse_uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value)
        .ok()
        .filter(|parsed| parsed.hyphenated().to_string() == value)
}

pub(super) fn last_reply(path: &Path) -> Option<String> {
    let mut last = None;
    for_each_entry(path, |entry| {
        if entry.is_main_reply() {
            last = entry.id().or(last);
        }
        true
    })
    .ok()?;
    last.map(|id| id.hyphenated().to_string())
}

pub(super) fn cut_at(path: &Path, prompt: &str) -> Result<Option<String>, TranscriptError> {
    let prompt = parse_uuid(prompt).ok_or(TranscriptError::ParentChain)?;
    let mut entries: HashMap<Uuid, (Option<Uuid>, bool, bool)> = HashMap::new();
    let mut start = None;
    let mut invalid = false;
    for_each_entry(path, |entry| {
        if start.is_some() {
            return true;
        }
        let Some(id) = entry.id() else {
            return true;
        };
        let parent = match entry.parent {
            Parent::Root => None,
            Parent::Id(id) => Some(id),
            _ => {
                invalid = true;
                None
            }
        };
        let ancestry = (
            parent,
            entry.is_main_reply(),
            entry.kind == Some("user") && entry.sidechain != Some(true),
        );
        if id == prompt {
            if entry.kind == Some("user") && entry.sidechain != Some(true) {
                start = Some(parent);
            } else {
                invalid = true;
            }
        } else if entries
            .insert(id, ancestry)
            .is_some_and(|previous| previous != ancestry)
        {
            invalid = true;
        }
        true
    })?;
    if invalid {
        return Err(TranscriptError::ParentChain);
    }
    let mut next = start.ok_or(TranscriptError::ParentChain)?;
    let cut = next;
    for _ in 0..MAX_HOPS {
        let Some(id) = next else {
            return Ok(None);
        };
        let &(parent, is_reply, is_prompt) =
            entries.get(&id).ok_or(TranscriptError::ParentChain)?;
        if is_reply {
            return Ok(cut.map(|id| id.hyphenated().to_string()));
        }
        if is_prompt {
            return Err(TranscriptError::ParentChain);
        }
        next = parent;
    }
    Err(TranscriptError::ParentChain)
}

fn for_each_entry(
    path: &Path,
    mut visit: impl FnMut(Entry<'_>) -> bool,
) -> Result<(), TranscriptError> {
    let file = std::fs::File::open(path).map_err(|_| TranscriptError::Unreadable)?;
    if file
        .metadata()
        .map_err(|_| TranscriptError::Unreadable)?
        .len()
        > MAX_TOTAL_BYTES
    {
        return Err(TranscriptError::ByteLimit);
    }
    let mut reader = std::io::BufReader::new(file.take(MAX_TOTAL_BYTES + 1));
    let mut line = Vec::new();
    let (mut total, mut count) = (0_u64, 0_usize);
    loop {
        line.clear();
        let read = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut line)
            .map_err(|_| TranscriptError::Unreadable)?;
        if read == 0 {
            return Ok(());
        }
        total += read as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(TranscriptError::ByteLimit);
        }
        if read > MAX_LINE_BYTES {
            return Err(TranscriptError::LineLimit);
        }
        count += 1;
        if count > MAX_ENTRIES {
            return Err(TranscriptError::EntryLimit);
        }
        if let Ok(entry) = serde_json::from_slice::<Entry<'_>>(&line)
            && !visit(entry)
        {
            return Ok(());
        }
    }
}

pub(super) fn validate_cut(path: &Path, at: &str) -> Result<(), TranscriptError> {
    let at = parse_uuid(at).ok_or(TranscriptError::ParentChain)?;
    let mut found = false;
    for_each_entry(path, |entry| {
        found |= entry.id() == Some(at)
            && entry.sidechain != Some(true)
            && matches!(entry.kind, Some("assistant" | "system" | "attachment"));
        true
    })?;
    if found {
        Ok(())
    } else {
        Err(TranscriptError::ParentChain)
    }
}

pub fn resolve_undo(
    config: &Path,
    session: &str,
    turn: &str,
) -> Result<Option<String>, TranscriptError> {
    let prompt = resolve_prompt_uuid(turn).ok_or(TranscriptError::ParentChain)?;
    let session = super::fork::claude_session(session);
    let path = transcript(config, session).ok_or(TranscriptError::Unreadable)?;
    cut_at(&path, &prompt)
}

fn resolve_prompt_uuid(turn: &str) -> Option<String> {
    super::bridge::message_uuid(turn)
        .or_else(|| parse_uuid(turn).map(|id| id.hyphenated().to_string()))
}
