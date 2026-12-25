use std::{
    fs::File,
    path::{Component, Path, PathBuf},
};

use sage_acp_core::{normalized_label_text, normalized_text};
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
const OTHER_NOTES: [&str; 2] = ["task.md", "walkthrough.md"];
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
                .filter(|file| turn.is_plan(file, session)),
            _ => None,
        });
        let has_usual_plan = turn.plan_file.as_deref().is_some_and(is_usual_plan);
        if (plan.as_deref()).is_some_and(|file| !has_usual_plan || is_usual_plan(file)) {
            turn.plan_file = plan;
        }
    }

    pub(super) fn without_own_file_changes(
        &self,
        events: Vec<StandardEvent>,
    ) -> Vec<StandardEvent> {
        events
            .into_iter()
            .filter_map(|event| self.without_own_file_change(event))
            .collect()
    }

    fn without_own_file_change(&self, mut event: StandardEvent) -> Option<StandardEvent> {
        let (StandardEvent::Item { external_key, .. }
        | StandardEvent::FilePair { external_key, .. }) = &event
        else {
            return Some(event);
        };
        let key = external_key.as_str();
        let tool = key.split_once(":diff:").map_or(key, |(tool, _)| tool);
        let own_file = self.active.as_ref().and_then(|active| {
            let root = self.own_files_root.as_deref();
            let turn = active.turn.as_ref()?;
            let session = active.external_id.as_str();
            let file = turn.own_file_of(root, session, tool)?;
            Some((turn.is_plan(&file, session), file))
        });
        let Some((is_plan, file)) = own_file else {
            return Some(event);
        };
        match &mut event {
            StandardEvent::FilePair { .. }
            | StandardEvent::Item {
                payload: NormalizedPayload::FileChangeDiff { .. },
                ..
            } => return None,
            StandardEvent::Item {
                payload:
                    NormalizedPayload::ToolCall {
                        category: category @ (ToolCategory::Edit | ToolCategory::Create),
                        label,
                        input_summary,
                        output_summary,
                        locations,
                        execution,
                        ..
                    },
                ..
            } => {
                let name = file.file_name()?.to_string_lossy();
                let shown = if is_plan {
                    "Drafted plan".to_owned()
                } else {
                    format!("Agent's own file {name}")
                };
                *category = ToolCategory::Think;
                *label = normalized_label_text("toolLabel", &shown).ok()?;
                (*input_summary, *output_summary) = (None, None);
                *locations = Default::default();
                execution.detail = None;
            }
            _ => {}
        }
        Some(event)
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

fn is_usual_plan(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name == PLAN_FILE)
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
    fn is_plan(&self, file: &Path, session: &str) -> bool {
        is_usual_plan(file)
            || self.access_mode == SessionAccessMode::Plan
                && file.extension().is_some_and(|kind| kind == "md")
                && (file.parent().and_then(Path::file_name)).is_some_and(|name| name == session)
                && !OTHER_NOTES
                    .iter()
                    .any(|note| file.file_name().is_some_and(|name| name == *note))
    }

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
