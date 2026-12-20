use std::collections::HashMap;

use sage_acp_protocol::file_diff::DiffRef;
use sage_domain::{repository::RepositoryRef, resource::ResourceRef};
use serde::{Deserialize, Serialize};

pub const MAX_EDITOR_REVIEW_FILES: usize = 300;
const MAX_ID_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorReviewScope {
    #[default]
    ThisTurn,
    ThisChat,
    AllGit,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorChatPopoverMode {
    #[default]
    Floating,
    Docked,
    Pill,
    Closed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExpandedPopoverMode {
    #[default]
    Floating,
    Docked,
}

impl From<ExpandedPopoverMode> for EditorChatPopoverMode {
    fn from(mode: ExpandedPopoverMode) -> Self {
        match mode {
            ExpandedPopoverMode::Floating => Self::Floating,
            ExpandedPopoverMode::Docked => Self::Docked,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorReviewOrigin {
    Changes,
    Artifact,
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EditorReviewGitScope {
    Staged,
    Unstaged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorReviewFile {
    pub resource: ResourceRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_ref: Option<DiffRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<RepositoryRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(default)]
    pub additions: Option<u32>,
    #[serde(default)]
    pub deletions: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_scope: Option<EditorReviewGitScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_turn: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub committed_in_turn: Option<bool>,
}

impl From<ResourceRef> for EditorReviewFile {
    fn from(resource: ResourceRef) -> Self {
        Self {
            resource,
            diff_ref: None,
            repository: None,
            operation: None,
            additions: None,
            deletions: None,
            git_scope: None,
            in_turn: None,
            committed_in_turn: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorReviewSession {
    pub project_id: String,
    pub chat_id: String,
    pub session_id: Option<String>,
    pub turn_id: Option<String>,
    #[serde(default)]
    pub turn_pinned: bool,
    pub scope: EditorReviewScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<EditorReviewOrigin>,
    pub files: Vec<EditorReviewFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_files: Option<Vec<EditorReviewFile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_resource: Option<ResourceRef>,
    pub popover_mode: EditorChatPopoverMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorReviewState {
    pub session: Option<EditorReviewSession>,
    pub last_expanded_popover_mode: ExpandedPopoverMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnterEditorReviewPayload {
    pub project_id: String,
    pub chat_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub turn_pinned: bool,
    #[serde(default)]
    pub scope: Option<EditorReviewScope>,
    #[serde(default)]
    pub origin: Option<EditorReviewOrigin>,
    pub files: Vec<EditorReviewFile>,
    #[serde(default)]
    pub turn_files: Option<Vec<EditorReviewFile>>,
    #[serde(default)]
    pub chat_files: Option<Vec<EditorReviewFile>>,
    #[serde(default)]
    pub active_resource: Option<ResourceRef>,
    #[serde(default)]
    pub popover_mode: Option<EditorChatPopoverMode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EditorReviewIntent {
    Enter(Box<EnterEditorReviewPayload>),
    Clear,
    SetScope {
        scope: EditorReviewScope,
    },
    SetActiveResource {
        active_resource: Option<ResourceRef>,
    },
    SyncFiles {
        turn_id: Option<String>,
        turn_files: Vec<EditorReviewFile>,
        chat_files: Vec<EditorReviewFile>,
    },
    SetPopoverMode {
        popover_mode: EditorChatPopoverMode,
    },
    TogglePopover,
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ID_BYTES && !value.chars().any(char::is_control)
}

fn bound_review_files(files: Vec<EditorReviewFile>) -> Vec<EditorReviewFile> {
    let mut index_by_key: HashMap<(String, String), usize> = HashMap::new();
    let mut deduped: Vec<EditorReviewFile> = Vec::new();
    for file in files {
        if file.resource.root_id.is_empty() || file.resource.relative_path.is_empty() {
            continue;
        }
        let key = (
            file.resource.root_id.clone(),
            file.resource.relative_path.clone(),
        );
        if let Some(&idx) = index_by_key.get(&key) {
            deduped[idx] = file;
        } else {
            if deduped.len() >= MAX_EDITOR_REVIEW_FILES {
                break;
            }
            index_by_key.insert(key, deduped.len());
            deduped.push(file);
        }
    }
    deduped
}

fn expanded_mode(mode: EditorChatPopoverMode) -> Option<ExpandedPopoverMode> {
    match mode {
        EditorChatPopoverMode::Floating => Some(ExpandedPopoverMode::Floating),
        EditorChatPopoverMode::Docked => Some(ExpandedPopoverMode::Docked),
        EditorChatPopoverMode::Pill | EditorChatPopoverMode::Closed => None,
    }
}

/// Pure, deterministic reducer for Editor mode's bounded single-chat review session.
pub fn reduce_editor_review(
    state: &EditorReviewState,
    intent: EditorReviewIntent,
) -> EditorReviewState {
    match intent {
        EditorReviewIntent::Enter(payload) => {
            let EnterEditorReviewPayload {
                project_id,
                chat_id,
                session_id,
                turn_id,
                turn_pinned,
                scope,
                origin,
                files,
                turn_files,
                chat_files,
                active_resource,
                popover_mode,
            } = *payload;
            let project_id = project_id.trim().to_owned();
            let chat_id = chat_id.trim().to_owned();
            if !valid_id(&project_id) || !valid_id(&chat_id) {
                return state.clone();
            }
            let files = bound_review_files(turn_files.unwrap_or(files));
            let chat_files = chat_files.map(bound_review_files);
            let scope = scope.unwrap_or(EditorReviewScope::ThisTurn);
            let popover_mode = popover_mode.unwrap_or(EditorChatPopoverMode::Floating);
            let active_resource = active_resource.or_else(|| {
                let first = match scope {
                    EditorReviewScope::ThisChat => chat_files
                        .as_deref()
                        .and_then(<[_]>::first)
                        .or_else(|| files.first()),
                    EditorReviewScope::ThisTurn | EditorReviewScope::AllGit => files
                        .first()
                        .or_else(|| chat_files.as_deref().and_then(<[_]>::first)),
                };
                first.map(|file| file.resource.clone())
            });
            let last_expanded_popover_mode =
                expanded_mode(popover_mode).unwrap_or(state.last_expanded_popover_mode);
            EditorReviewState {
                session: Some(EditorReviewSession {
                    project_id,
                    chat_id,
                    session_id,
                    turn_id,
                    turn_pinned,
                    scope,
                    origin,
                    files,
                    chat_files,
                    active_resource,
                    popover_mode,
                }),
                last_expanded_popover_mode,
            }
        }
        EditorReviewIntent::Clear => EditorReviewState {
            session: None,
            last_expanded_popover_mode: state.last_expanded_popover_mode,
        },
        EditorReviewIntent::SetScope { scope } => {
            let mut next = state.clone();
            if let Some(session) = next.session.as_mut() {
                session.scope = scope;
            }
            next
        }
        EditorReviewIntent::SetActiveResource { active_resource } => {
            let mut next = state.clone();
            if let Some(session) = next.session.as_mut() {
                session.active_resource = active_resource;
            }
            next
        }
        EditorReviewIntent::SyncFiles {
            turn_id,
            turn_files,
            chat_files,
        } => {
            let mut next = state.clone();
            if let Some(session) = next.session.as_mut() {
                session.turn_id = turn_id;
                session.files = bound_review_files(turn_files);
                session.chat_files = Some(bound_review_files(chat_files));
                if session.active_resource.is_none() {
                    let first = match session.scope {
                        EditorReviewScope::ThisChat => session
                            .chat_files
                            .as_deref()
                            .and_then(<[_]>::first)
                            .or_else(|| session.files.first()),
                        EditorReviewScope::ThisTurn | EditorReviewScope::AllGit => session
                            .files
                            .first()
                            .or_else(|| session.chat_files.as_deref().and_then(<[_]>::first)),
                    };
                    session.active_resource = first.map(|f| f.resource.clone());
                }
            }
            next
        }
        EditorReviewIntent::SetPopoverMode { popover_mode } => {
            let mut next = state.clone();
            if let Some(session) = next.session.as_mut() {
                session.popover_mode = popover_mode;
                if let Some(expanded) = expanded_mode(popover_mode) {
                    next.last_expanded_popover_mode = expanded;
                }
            }
            next
        }
        EditorReviewIntent::TogglePopover => {
            let mut next = state.clone();
            if let Some(session) = next.session.as_mut() {
                session.popover_mode = match session.popover_mode {
                    EditorChatPopoverMode::Closed | EditorChatPopoverMode::Pill => {
                        next.last_expanded_popover_mode.into()
                    }
                    EditorChatPopoverMode::Floating | EditorChatPopoverMode::Docked => {
                        EditorChatPopoverMode::Pill
                    }
                };
            }
            next
        }
    }
}
