use sage_acp_protocol::lifecycle::TurnState;
use sage_acp_store::{ItemContent, TurnProjection};
use sage_ui_model::TurnViewModel;

pub(super) struct RetryFolding {
    pub folded_into_next: Vec<bool>,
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

/// Folds consecutive failed/stopped turns whose user prompt matches the immediately following
/// retry turn so the transcript shows ONE user bubble with an expandable `"N failed attempts"`
/// disclosure underneath it.
pub(super) fn compute_retry_folding(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
) -> RetryFolding {
    let len = turns.len();
    let mut folded_into_next = vec![false; len];
    let mut prior_attempts = vec![Vec::new(); len];
    let mut pending_chain: Vec<usize> = Vec::new();
    for i in 0..len {
        let prompt_i = turn_first_prompt_trimmed(turns[i].0, turns[i].1);
        let next_same = i + 1 < len
            && prompt_i.is_some()
            && prompt_i == turn_first_prompt_trimmed(turns[i + 1].0, turns[i + 1].1);
        if next_same && is_foldable_failed_attempt(turns[i].0, turns[i].1) {
            folded_into_next[i] = true;
            pending_chain.push(i);
        } else if !pending_chain.is_empty() {
            prior_attempts[i] = std::mem::take(&mut pending_chain);
        }
    }
    RetryFolding {
        folded_into_next,
        prior_attempts,
    }
}

pub(super) fn row_of_turn(
    turns: &[(&TurnViewModel, &TurnProjection, bool)],
    turn_idx: usize,
) -> usize {
    let folded = compute_retry_folding(turns).folded_into_next;
    folded
        .iter()
        .take(turn_idx)
        .filter(|folded| !**folded)
        .count()
}
