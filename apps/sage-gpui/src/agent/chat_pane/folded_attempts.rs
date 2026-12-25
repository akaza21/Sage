use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, ItemProjection, TurnProjection};
use sage_ui_model::TurnViewModel;
use sage_workbench_store::TranscriptDisplayPrefs;

use super::display_prefs::is_working_item_visible;
use super::error_format::shows_terminal_banner;
use super::format::collect_turn_file_changes;
use super::subagent_group::{is_grouped_subagent_item, turn_subagents};

pub(super) struct RetryFolding {
    pub without_row: Vec<bool>,
    pub prior_attempts: Vec<Vec<usize>>,
}

pub(super) fn turn_first_prompt_trimmed<'a>(
    vm: &TurnViewModel,
    proj: &'a TurnProjection,
) -> Option<&'a str> {
    let pid = vm.prompt_item_ids.first()?;
    proj.items
        .as_slice()
        .iter()
        .find(|i| &i.id == pid)
        .and_then(|i| match &i.content {
            ItemContent::UserPrompt { text } | ItemContent::Text { text, .. } => {
                let t = text.as_str().trim();
                (!t.is_empty()).then_some(t)
            }
            _ => None,
        })
}

fn is_foldable_failed_attempt(vm: &TurnViewModel, proj: &TurnProjection) -> bool {
    let terminal_failure = vm.failed
        || vm.stopped
        || vm.failure_item_id.is_some()
        || matches!(proj.state, TurnState::Failed | TurnState::Cancelled)
        || proj.terminal_reason.is_some();
    !vm.running && terminal_failure && vm.final_answer_id.is_none()
}

fn shows_nothing(vm: &TurnViewModel, turn: &TurnProjection, prefs: TranscriptDisplayPrefs) -> bool {
    let items = turn.items.as_slice();
    let is_seen = |item: &ItemProjection| {
        matches!(item.content, ItemContent::Image { .. })
            || vm.working_item_ids.contains(&item.id)
                && is_working_item_visible(item, prefs)
                && !is_grouped_subagent_item(item)
    };
    vm.terminal
        && vm.prompt_item_ids.is_empty()
        && vm.final_answer_id.is_none()
        && vm.plan_item_id.is_none()
        && !shows_terminal_banner(vm, turn)
        && !items.iter().any(is_seen)
        && turn_subagents(items).is_empty()
        && collect_turn_file_changes(items).0.is_empty()
}

/// Folds consecutive failed/stopped turns whose user prompt matches the immediately following
/// retry turn so the transcript shows ONE user bubble with an expandable `"N failed attempts"`
/// disclosure underneath it.
pub(super) fn compute_retry_folding(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
    prefs: TranscriptDisplayPrefs,
) -> RetryFolding {
    let len = turns.len();
    let mut without_row: Vec<_> = turns
        .iter()
        .map(|(vm, turn, _)| shows_nothing(vm, turn, prefs))
        .collect();
    let mut prior_attempts = vec![Vec::new(); len];
    let mut pending_chain: Vec<usize> = Vec::new();
    for i in 0..len {
        let prompt_i = turn_first_prompt_trimmed(turns[i].0, turns[i].1);
        let next_same = i + 1 < len
            && prompt_i.is_some()
            && prompt_i == turn_first_prompt_trimmed(turns[i + 1].0, turns[i + 1].1);
        if next_same && is_foldable_failed_attempt(turns[i].0, turns[i].1) {
            without_row[i] = true;
            pending_chain.push(i);
        } else if !pending_chain.is_empty() {
            prior_attempts[i] = std::mem::take(&mut pending_chain);
        }
    }
    RetryFolding {
        without_row,
        prior_attempts,
    }
}

pub(super) fn row_of_turn(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
    turn_idx: usize,
    prefs: TranscriptDisplayPrefs,
) -> usize {
    let without_row = compute_retry_folding(turns, prefs).without_row;
    without_row[..turn_idx]
        .iter()
        .filter(|without| !**without)
        .count()
}
