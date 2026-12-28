use sage_acp_protocol::intent::TextPhase;
use sage_acp_store::{ItemContent, ItemProjection, TextRole};

/// The text that stays in view under the folded steps. An answer that the agent names keeps its
/// place when a subagent ends after it.
pub(crate) fn final_answer<'a>(
    chrono: &[&'a ItemProjection],
    terminal: bool,
) -> Option<&'a ItemProjection> {
    let mut newest = chrono.iter().rev().copied();
    if !terminal {
        return newest
            .next()
            .filter(|item| phase(item).is_some_and(|phase| phase != Some(TextPhase::Commentary)));
    }
    let last = newest.find(|item| {
        !matches!(
            item.content,
            ItemContent::Plan { .. }
                | ItemContent::ThoughtSummary { .. }
                | ItemContent::Error { .. }
                | ItemContent::UserPrompt { .. }
        )
    })?;
    if phase(last) == Some(None) {
        return Some(last);
    }
    let mut newest = chrono.iter().rev().copied();
    newest
        .find(|item| phase(item) == Some(Some(TextPhase::FinalAnswer)))
        .or(Some(last).filter(|item| phase(item).is_some()))
}

/// The phase of an assistant's text. `None` for anything else.
fn phase(item: &ItemProjection) -> Option<Option<TextPhase>> {
    match &item.content {
        ItemContent::Text {
            role: TextRole::Assistant,
            phase,
            ..
        } => Some(*phase),
        _ => None,
    }
}
