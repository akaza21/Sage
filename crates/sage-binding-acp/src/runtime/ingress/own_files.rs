use std::{
    fs::File,
    path::{Component, Path, PathBuf},
};

use sage_acp_core::normalized_text;
use sage_acp_protocol::{
    contract::RequiredText, intent::NormalizedPayload, lifecycle::ItemLifecycle,
};
use sage_core::bounded_read::read_capped;
use serde_json::Value;

use super::super::StandardAcpRuntime;
use super::{
    PromptTerminal, StandardEvent, path::path_inside, path_norm::normalize_acp_path_lexical,
};

const PLAN_FILE: &str = "implementation_plan.md";
const PLAN_BYTES_MAX: usize = 262_144;

impl StandardAcpRuntime {
    pub(super) fn own_file_of_update(&self, value: &Value) -> Option<PathBuf> {
        let update = value.pointer("/params/update")?;
        let entries = ["locations", "content"]
            .into_iter()
            .filter_map(|list| update.get(list)?.as_array())
            .flatten()
            .filter_map(|entry| entry.get("path"));
        let mut files = entries
            .chain(update.pointer("/rawInput/Path"))
            .map(|path| self.own_file(path.as_str()?))
            .collect::<Option<Vec<_>>>()?;
        files.pop()
    }

    fn own_file(&self, raw: &str) -> Option<PathBuf> {
        let session = Path::new(self.active.as_ref()?.external_id.as_str());
        let mut parts = session.components();
        if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() {
            return None;
        }
        let folder = self
            .own_files_root
            .as_ref()?
            .join(session)
            .canonicalize()
            .ok()?;
        let file = normalize_acp_path_lexical(raw)?;
        path_inside(&folder, file.to_str()?).then_some(file)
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

pub(super) fn is_plan_file(file: &Path) -> bool {
    file.file_name().is_some_and(|name| name == PLAN_FILE)
}
