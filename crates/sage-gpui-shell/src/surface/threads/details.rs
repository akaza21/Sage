use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::SharedString;
use sage_core::text::clip_utf8;

use crate::shell::chat_search_text::lines_without_diagrams;
use crate::shell::clean_search_snippet_markdown;
use sage_gpui_core::state::{ThreadKey, ThreadRow, ThreadSummary, WorkbenchState};

const MAX_LINE_BYTES: usize = 512;

pub(in crate::surface) struct ThreadDetails {
    summary: Arc<ThreadSummary>,
    pub(super) result: Option<SharedString>,
    pub(super) chat_results: HashMap<String, SharedString>,
}

impl ThreadDetails {
    fn new(summary: Arc<ThreadSummary>) -> Self {
        let chat_results = summary
            .chat_results
            .iter()
            .map(|(chat_id, result)| (chat_id.clone(), one_line(&result.text)))
            .collect();
        Self {
            result: summary.result.as_ref().map(|result| one_line(&result.text)),
            chat_results,
            summary,
        }
    }
}

pub(in crate::surface) fn refresh_details(
    details: &mut HashMap<String, Rc<ThreadDetails>>,
    shown: &[Arc<ThreadRow>],
    keep: impl Fn(&str) -> bool,
    state: &WorkbenchState,
) -> bool {
    details.retain(|id, _| keep(id) || shown.iter().any(|row| row.thread.thread_id == *id));
    let mut changed = false;
    for row in shown {
        let id = &row.thread.thread_id;
        if let Some(summary) = state.thread_summary_on_host(row.host_id, id)
            && (details.get(id)).is_none_or(|known| !Arc::ptr_eq(&known.summary, summary))
        {
            details.insert(id.clone(), Rc::new(ThreadDetails::new(summary.clone())));
            changed = true;
        }
    }
    changed
}

/// Host-qualified details projection (`#1395`, `#1397`): only reads summaries that are already
/// cached for active/expanded rows and never triggers any outcome body fetch on its own.
pub(super) fn refresh_details_by_key(
    details: &mut HashMap<ThreadKey, Rc<ThreadDetails>>,
    shown: &[Arc<ThreadRow>],
    keep: impl Fn(&ThreadKey) -> bool,
    state: &WorkbenchState,
) -> bool {
    details.retain(|key, _| {
        keep(key)
            || shown
                .iter()
                .any(|row| row.host_id == key.host_id && row.thread.thread_id == key.thread_id)
    });
    let mut changed = false;
    for row in shown {
        let key = row.key();
        if let Some(summary) = state.thread_summary_on_host(row.host_id, &row.thread.thread_id)
            && (details.get(&key)).is_none_or(|known| !Arc::ptr_eq(&known.summary, summary))
        {
            details.insert(key, Rc::new(ThreadDetails::new(summary.clone())));
            changed = true;
        }
    }
    changed
}

pub(super) fn one_line(text: &str) -> SharedString {
    let text: Vec<_> = lines_without_diagrams(text.trim()).collect();
    clean_search_snippet_markdown(clip_utf8(&text.join("\n"), MAX_LINE_BYTES)).into()
}
