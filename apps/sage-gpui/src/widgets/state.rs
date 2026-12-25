use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Entity};
use sage_core::widget_spec::{
    MAX_ACTION_PROMPT_CHARS, WidgetSpec, WidgetSpecError, parse_and_validate_widget,
};

use crate::state::WorkbenchState;

type CheckedSpec = Result<Arc<WidgetSpec>, WidgetSpecError>;

#[derive(Default)]
pub(super) struct WidgetLocalState {
    parsed: Option<(String, CheckedSpec)>,
    pub(super) open_tabs: HashMap<String, usize>,
    pub(super) checked: HashMap<String, bool>,
    pub(super) sorted: HashMap<String, TableSort>,
}

#[derive(Clone, Copy)]
pub(super) struct TableSort {
    pub(super) column: usize,
    pub(super) ascending: bool,
}

impl WidgetLocalState {
    pub(super) fn spec_of(&mut self, json: &str) -> CheckedSpec {
        if let Some((_, spec)) = self.parsed.as_ref().filter(|(of, _)| of == json) {
            return spec.clone();
        }
        let spec = parse_and_validate_widget(json).map(Arc::new);
        *self = Self {
            parsed: Some((json.to_owned(), spec.clone())),
            ..Self::default()
        };
        spec
    }

    pub(super) fn sort_by(&mut self, table: String, column: usize) {
        let sort = self.sorted.get(&table);
        let ascending = sort.is_none_or(|sort| sort.column != column || !sort.ascending);
        self.sorted.insert(table, TableSort { column, ascending });
    }
}

pub(super) fn write_prompt_to_composer(state: &Entity<WorkbenchState>, prompt: &str, cx: &mut App) {
    let prompt = prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > MAX_ACTION_PROMPT_CHARS {
        return;
    }
    state.update(cx, |state, cx| {
        let draft = state.composer_drafts.entry(state.active_chat_key());
        let draft = draft.or_default();
        let message = if draft.contains(prompt) {
            "Action prompt is already in the chat composer."
        } else {
            *draft = match draft.trim_end() {
                "" => prompt.to_owned(),
                written => format!("{written}\n\n{prompt}"),
            };
            "Staged action prompt in chat composer."
        };
        state.push_toast(message, false);
        cx.notify();
    });
}
