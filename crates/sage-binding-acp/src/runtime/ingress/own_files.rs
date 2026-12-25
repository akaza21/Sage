use std::{
    fs::File,
    path::{Component, Path, PathBuf},
};

use sage_acp_core::normalized_text;
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::RequiredText,
    intent::{NormalizedPayload, ToolCategory},
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::bounded_read::read_capped;
use serde_json::Value;

use super::super::super::translator::tool_classify::PATH_KEYS;
use super::super::{StandardAcpRuntime, TurnIntent};
use super::{
    PromptTerminal, StandardEvent, path::path_inside, path_norm::normalize_acp_path_lexical,
};

const PLAN_FILE: &str = "implementation_plan.md";
const PLAN_BYTES_MAX: usize = 262_144;

const TOOL_PATHS_MAX: usize = 64;

impl StandardAcpRuntime {
    pub(super) fn paths_named_by_tool(&self, value: &Value) -> Option<(String, Vec<String>)> {
        self.own_files_root.as_ref()?;
        let update = value.pointer("/params/update")?;
        let tool = update.get("toolCallId")?.as_str()?;
        let mut paths = Vec::new();
        named_paths(update, &mut paths);
        Some((tool.to_owned(), paths))
    }

    pub(super) fn remember_plan(&mut self, events: &[StandardEvent]) {
        let root = self.own_files_root.as_deref();
        let Some(active) = self.active.as_mut() else {
            return;
        };
        let session = active.external_id.as_str();
        let turn = active.turn.as_mut();
        let Some(turn) = turn.filter(|turn| turn.access_mode == SessionAccessMode::Plan) else {
            return;
        };
        let plan = events.iter().find_map(|event| match event {
            StandardEvent::Item {
                external_key,
                tool_state: Some(ToolState::Completed),
                payload:
                    NormalizedPayload::ToolCall {
                        category: ToolCategory::Edit | ToolCategory::Create,
                        ..
                    },
                ..
            } => turn
                .own_file_of(root, session, external_key.as_str())
                .filter(|file| file.file_name().is_some_and(|name| name == PLAN_FILE)),
            _ => None,
        });
        if plan.is_some() {
            turn.plan_file = plan;
        }
    }

    pub(super) fn finished_plan(&self, ending: &[StandardEvent]) -> Option<StandardEvent> {
        ending
            .iter()
            .any(|event| {
                matches!(
                    event,
                    StandardEvent::TurnTerminal(PromptTerminal::Completed)
                )
            })
            .then_some(())?;
        let active = self.active.as_ref()?;
        let turn = active.turn.as_ref()?;
        let own_files = own_folder(self.own_files_root.as_deref(), active.external_id.as_str())?;
        let file = own_file(&own_files, turn.plan_file.as_ref()?.to_str()?)?;
        let bytes = read_capped(File::open(file).ok()?, PLAN_BYTES_MAX as u64).ok()??;
        let plan = String::from_utf8(bytes).ok()?;
        Some(StandardEvent::Item {
            external_key: RequiredText::new(
                "externalItemId",
                format!("{}-plan", turn.external_id.as_str()),
            )
            .ok()?,
            lifecycle: ItemLifecycle::Completed,
            tool_state: None,
            payload: NormalizedPayload::Plan {
                summary: normalized_text::<PLAN_BYTES_MAX>("planMarkdown", &plan).ok()?,
            },
        })
    }
}

fn own_folder(root: Option<&Path>, session: &str) -> Option<PathBuf> {
    let session = Path::new(session);
    let mut parts = session.components();
    if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
        return None;
    }
    Some(root?.canonicalize().ok()?.join(session))
}

fn own_file(folder: &Path, raw: &str) -> Option<PathBuf> {
    let file = normalize_acp_path_lexical(raw)?;
    path_inside(folder, file.to_str()?).then_some(file)
}

impl TurnIntent {
    pub(super) fn remember_paths(&mut self, (tool, paths): (String, Vec<String>)) {
        let known = self.tool_paths.entry(tool).or_default();
        known.extend(paths);
        if known.len() > TOOL_PATHS_MAX {
            *known = [String::new()].into();
        }
    }

    pub(super) fn own_file_of(
        &self,
        root: Option<&Path>,
        session: &str,
        tool: &str,
    ) -> Option<PathBuf> {
        let paths = self.tool_paths.get(tool)?;
        let folder = own_folder(root, session)?;
        let files: Option<Vec<_>> = paths.iter().map(|path| own_file(&folder, path)).collect();
        files?.pop()
    }
}

fn named_paths(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                if PATH_KEYS.contains(&name.as_str()) {
                    found.push(value.as_str().unwrap_or_default().to_owned());
                } else {
                    named_paths(value, found);
                }
            }
        }
        Value::Array(entries) => entries.iter().for_each(|entry| named_paths(entry, found)),
        _ => {}
    }
}
