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

impl StandardAcpRuntime {
    pub(super) fn files_named_by_tool(&self, value: &Value) -> Option<NamedFiles> {
        self.own_files_root.as_ref()?;
        let update = value.pointer("/params/update")?;
        let tool = update.get("toolCallId")?.as_str()?;
        let mut paths = Vec::new();
        named_paths(update, &mut paths);
        let last = paths.len().checked_sub(1)?;
        let own: Option<Vec<_>> = paths
            .into_iter()
            .map(|path| self.own_file(path.as_str()?))
            .collect();
        Some((
            tool.to_owned(),
            own.map(|mut files| files.swap_remove(last)),
        ))
    }

    fn own_file(&self, raw: &str) -> Option<PathBuf> {
        let session = Path::new(self.active.as_ref()?.external_id.as_str());
        let mut parts = session.components();
        if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
            return None;
        }
        let root = self.own_files_root.as_ref()?.canonicalize().ok()?;
        let file = normalize_acp_path_lexical(raw)?;
        path_inside(&root.join(session), file.to_str()?).then_some(file)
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
        let turn = self.active.as_ref()?.turn.as_ref()?;
        let file = self.own_file(turn.plan_file.as_ref()?.to_str()?)?;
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

pub(super) type NamedFiles = (String, Option<PathBuf>);

impl TurnIntent {
    pub(super) fn remember_files(&mut self, (tool, own): NamedFiles) {
        self.tool_files
            .entry(tool)
            .and_modify(|known| *known = known.take().and(own.clone()))
            .or_insert(own);
    }

    pub(super) fn own_file_of(&self, tool: &str) -> Option<&PathBuf> {
        self.tool_files.get(tool)?.as_ref()
    }

    pub(super) fn remember_plan(&mut self, events: &[StandardEvent]) {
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
            } => self
                .own_file_of(external_key.as_str())
                .filter(|file| file.file_name().is_some_and(|name| name == PLAN_FILE)),
            _ => None,
        });
        if self.access_mode == SessionAccessMode::Plan && plan.is_some() {
            self.plan_file = plan.cloned();
        }
    }
}

fn named_paths<'a>(value: &'a Value, found: &mut Vec<&'a Value>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                if PATH_KEYS.contains(&name.as_str()) {
                    found.push(value);
                } else {
                    named_paths(value, found);
                }
            }
        }
        Value::Array(entries) => entries.iter().for_each(|entry| named_paths(entry, found)),
        _ => {}
    }
}
