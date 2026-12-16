//! Composer availability gating, prompt composition, and slash/send dispatch.

use gpui::{App, Entity};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessTransport;
use sage_ui_model::{
    ComposerAvailabilityInput, ComposerHarnessDiscoveryPhase, ComposerViewModel,
    project_composer_view,
};

#[path = "dispatch_model.rs"]
mod dispatch_model;
pub(super) use dispatch_model::format_model_parts;
pub use dispatch_model::{HarnessAccessSwitchOutcome, resolve_harness_switch_access_mode};

use super::inline_popovers::{SlashAction, parse_sage_builtin_slash};
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use crate::runtime::SlashCommandEntry;
use crate::state::{
    ActiveOverlay, ComposerAttachment, ComposerContextChip, DRAFT_CHAT_KEY, LoadedChat,
    PendingSendSnapshot, RightPaneLens, WorkbenchState,
};

pub fn resolve_composer_slash_commands(
    s: &WorkbenchState,
    chat_key: &str,
    loaded: Option<&LoadedChat>,
) -> Vec<SlashCommandEntry> {
    let harness_id = s
        .harness_for_chat(chat_key)
        .map(|h| h.id.as_str())
        .or_else(|| s.selected_harness().map(|h| h.id.as_str()))
        .or(s.selected_harness_id.as_deref())
        .unwrap_or("");
    let selected_binding = s
        .harnesses
        .iter()
        .find(|h| h.id == harness_id)
        .and_then(|h| h.binding_id.as_deref());
    let (pid, cid, sid, epoch) = match loaded {
        Some(l) => {
            let sid = l.page.current_session_id.as_ref();
            let session =
                sid.and_then(|cur| l.page.sessions.as_slice().iter().find(|se| &se.id == cur));
            let same_harness = session.is_some_and(|se| {
                selected_binding.is_none_or(|b| se.binding_id.as_str() == b)
                    || se.binding_id.as_str() == harness_id
            });
            if same_harness {
                let epoch = session
                    .and_then(|se| se.runtime_epoch)
                    .or_else(|| sage_acp_protocol::contract::RuntimeEpoch::new(1).ok());
                (
                    Some(l.view.project_id.as_str()),
                    Some(l.view.chat_id.as_str()),
                    sid.map(|s| s.as_str()),
                    epoch,
                )
            } else {
                (None, None, None, None)
            }
        }
        None => (None, None, None, None),
    };
    s.runtime
        .slash_commands_for_composer(pid, cid, sid, epoch, harness_id)
}

pub(super) fn compute_composer_view_model(
    s: &WorkbenchState,
    chat_key: &str,
    loaded: Option<&LoadedChat>,
    composed: &str,
    has_images: bool,
) -> ComposerViewModel {
    let active_turn = s.is_chat_busy(chat_key);
    let cur_h = s
        .harness_for_chat(chat_key)
        .or_else(|| s.selected_harness());
    let session_state = loaded.and_then(|l| {
        let sid = l.page.current_session_id.as_ref()?;
        l.page
            .sessions
            .as_slice()
            .iter()
            .find(|se| se.id == *sid)
            .map(|se| se.state)
    });
    let discovery_phase =
        if cur_h.is_some_and(|h| h.install_state == "detecting" || h.version_checking) {
            ComposerHarnessDiscoveryPhase::Checking
        } else {
            ComposerHarnessDiscoveryPhase::Ready
        };
    project_composer_view(&ComposerAvailabilityInput {
        active_turn,
        available_binding: cur_h.is_some_and(|h| h.binding_id.is_some()),
        chat_loading: chat_key != DRAFT_CHAT_KEY
            && loaded.is_none()
            && !active_turn
            && !s.chat_load_errors.contains_key(chat_key),
        harness_available: cur_h.is_some_and(|h| h.install_state == "available"),
        harness_discovery_phase: discovery_phase,
        selected_harness_name: cur_h.map(|h| h.name.clone()),
        use_native_acp: cur_h.is_some_and(|h| h.transport == HarnessTransport::Acp),
        session_state,
        session_can_prompt: true,
        effective_prompt_bytes: composed.len(),
        has_prompt_content: !composed.trim().is_empty() || has_images,
        ..Default::default()
    })
}

pub(super) fn can_dispatch_composer(
    s: &WorkbenchState,
    chat_key: &str,
    loaded: Option<&LoadedChat>,
    composed: &str,
    has_images: bool,
) -> (ComposerViewModel, bool) {
    let vm = compute_composer_view_model(s, chat_key, loaded, composed, has_images);
    let allowed = vm.can_send || vm.can_queue;
    (vm, allowed)
}

pub(super) fn compose_prompt(
    body: &str,
    attachments: &[ComposerAttachment],
    chips: &[ComposerContextChip],
) -> String {
    let trimmed = body.trim_start();
    let lower_cmd = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(lower_cmd.as_str(), "/compact" | "/clear") {
        return body.to_owned();
    }
    let mut parts: Vec<String> = Vec::with_capacity(attachments.len() + chips.len() + 1);
    let slash_first = trimmed.starts_with('/');
    if slash_first && !body.is_empty() {
        parts.push(body.to_owned());
    }
    parts.extend(
        attachments
            .iter()
            .filter(|a| a.image_bytes.is_none())
            .map(|a| format!("[Attachment: {} ({})]\n{}", a.label, a.kind, a.content)),
    );
    parts.extend(
        chips
            .iter()
            .map(|c| format!("[Context: {}]\n{}", c.label, c.payload)),
    );
    if !slash_first && !body.is_empty() {
        parts.push(body.to_owned());
    }
    parts.join("\n\n")
}

pub(super) fn extract_mention_at_cursor(
    text: &str,
    cursor_byte: usize,
) -> Option<(usize, usize, &str)> {
    let mut cursor = cursor_byte.min(text.len());
    while cursor > 0 && !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let before = &text[..cursor];
    let start = before
        .rfind(char::is_whitespace)
        .map(|idx| idx + before[idx..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(0);
    let prefix = &text[start..cursor];
    let query = prefix.strip_prefix('@')?;
    let after = &text[cursor..];
    let end = cursor + after.find(char::is_whitespace).unwrap_or(after.len());
    Some((start, end, query))
}

pub(super) fn extract_mention_query(text: &str) -> Option<&str> {
    extract_mention_at_cursor(text, text.len()).map(|(_, _, query)| query)
}

/// Maps a logical `selected_idx` in `ranked_slash_entries(query, commands)` to the child index
/// inside `render_slash_popover`'s scroll container (accounting for section headers).
pub(super) fn slash_scroll_child_index(
    query: &str,
    commands: &[SlashCommandEntry],
    selected_idx: usize,
) -> usize {
    let entries = super::inline_popovers::ranked_slash_entries(query, commands);
    if entries.is_empty() {
        return 0;
    }
    let clamped = selected_idx.min(entries.len() - 1);
    if !query.trim().trim_start_matches('/').is_empty() {
        return clamped + 1;
    }
    let harness_count = entries.iter().filter(|e| !e.is_sage_builtin).count();
    if harness_count == 0 || clamped < harness_count {
        clamped + 1
    } else {
        clamped + 2
    }
}

pub(super) fn execute_slash_action(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    plan_mode: &mut bool,
    action: SlashAction,
    cx: &mut App,
) {
    if matches!(action, SlashAction::Plan) {
        *plan_mode = !*plan_mode;
        let on = *plan_mode;
        state.update(cx, |s, cx| {
            let key = resolve_slot_chat_id(s, slot).unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
            if on {
                s.composer_plan_modes.insert(key, true);
                s.push_toast("Plan mode enabled", false);
            } else {
                s.composer_plan_modes.remove(&key);
                s.push_toast("Plan mode disabled", false);
            }
            cx.notify();
        });
        return;
    }
    state.update(cx, |s, cx| match action {
        SlashAction::ClearDraft => {
            let key = resolve_slot_chat_id(s, slot).unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
            s.clear_composer_extras(&key, cx);
        }
        SlashAction::Changes => s.open_right_pane_lens(RightPaneLens::Changes, cx),
        SlashAction::Overview => {
            s.overlay = Some(ActiveOverlay::Overview);
            cx.notify();
        }
        SlashAction::Files => {
            s.overlay = Some(ActiveOverlay::QuickOpen);
            cx.notify();
        }
        SlashAction::Usage => s.start_quota_refresh_with_toast(cx),
        SlashAction::Editor => s.set_window_mode(WorkbenchWindowMode::Editor, cx),
        SlashAction::Settings => s.open_settings(cx),
        SlashAction::New => s.create_projectless_new_chat(cx),
        SlashAction::Plan => {}
    });
}

pub(super) fn execute_send_or_queue(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    raw: &str,
    plan_mode: &mut bool,
    cx: &mut App,
) -> bool {
    // Route exact Sage-local slash commands directly; dispatch all other `/...` commands to the live harness.
    if let Some(action) = parse_sage_builtin_slash(raw) {
        execute_slash_action(state, slot, plan_mode, action, cx);
        return true;
    }
    let current_plan_mode = *plan_mode;
    state.update(cx, |s, cx| {
        let chat_id = resolve_slot_chat_id(s, slot);
        let chat_key = chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY).to_owned();
        let attachments = s.attachments_for(&chat_key).to_vec();
        let chips = s.context_chips_for(&chat_key).to_vec();
        let mut images: Vec<_> = attachments
            .iter()
            .filter_map(|a| {
                let bytes = a.image_bytes.as_ref()?;
                super::native_picker::remember_attached_image_name(bytes, &a.label);
                Some((a.image_media_type?, bytes.clone()))
            })
            .collect();
        for chip in &chips {
            images.extend(chip.images.iter().cloned());
        }
        images.truncate(crate::state::MAX_ATTACHMENTS);
        let has_images = !images.is_empty();
        let mut composed = compose_prompt(raw, &attachments, &chips);
        if composed.trim().is_empty() && !has_images {
            return false;
        }
        if composed.trim().is_empty() && has_images {
            composed = "Inspect the attached image.".to_owned();
        }
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let (vm, allowed) = can_dispatch_composer(s, &chat_key, loaded, &composed, has_images);
        if !allowed {
            if let Some(reason) = vm.disabled_reason {
                s.push_toast(reason, true);
                cx.notify();
            }
            return false;
        }
        let ok = if vm.can_queue {
            chat_id.as_deref().is_some_and(|cid| {
                s.queue_prompt_with_plan_and_images(cid, composed, current_plan_mode, images, cx)
            })
        } else {
            let snapshot = PendingSendSnapshot {
                raw_draft: raw.to_owned(),
                attachments,
                chips,
            };
            s.dispatch_prompt_with_snapshot(
                chat_id,
                composed,
                current_plan_mode,
                images,
                Some(snapshot),
                cx,
            )
            .is_ok()
        };
        if ok {
            s.clear_composer_extras(&chat_key, cx);
        }
        ok
    })
}

#[cfg(test)]
mod tests {
    use sage_domain::harness::ModelOption;

    use super::{
        dispatch_model::humanize_model_slug, extract_mention_at_cursor, format_model_parts,
        slash_scroll_child_index,
    };
    use crate::agent::composer::queued::replace_mention_at_cursor;
    use crate::runtime::SlashCommandEntry;

    #[test]
    fn persisted_raw_model_slugs_format_to_friendly_display_names() {
        let catalog = vec![ModelOption {
            id: "gemini-4-neon-high".into(),
            name: "Gemini 4 Neon (High)".into(),
            description: None,
            is_default: Some(true),
            context_window: None,
            effort_levels: Some(vec!["low".into(), "medium".into(), "high".into()]),
        }];
        assert_eq!(
            format_model_parts(&catalog, Some("gemini-4-neon"), Some("high")),
            ("Gemini 4 Neon".into(), Some("High".into()))
        );
        assert_eq!(
            format_model_parts(&[], Some("gemini-4-neon"), None),
            ("Gemini 4 Neon".into(), None)
        );
        assert_eq!(
            format_model_parts(&[], Some("claude-opus-4-6"), Some("high")),
            ("Claude Opus 4.6".into(), Some("High".into()))
        );
        assert_eq!(
            humanize_model_slug("anthropic/claude-sonnet-4-5-20250929"),
            "Claude Sonnet 4.5"
        );
        assert_eq!(humanize_model_slug("gpt-6.3-astra"), "GPT-6.3 Astra");
        assert_eq!(
            humanize_model_slug("gemini-4-neon-xhigh"),
            "Gemini 4 Neon (Extra)"
        );
        assert_eq!(humanize_model_slug("o3-mini"), "o3 Mini");
    }

    #[test]
    fn cursor_mention_and_slash_scroll_contracts() {
        assert_eq!(
            extract_mention_at_cursor("fix @src/ma please", 11),
            Some((4, 11, "src/ma"))
        );
        assert_eq!(extract_mention_at_cursor("fix @src/ma please", 18), None);
        assert_eq!(extract_mention_at_cursor("mail a@b.com now", 12), None);
        let (replaced, caret) = replace_mention_at_cursor("fix @src/ma please", 11, "src/main.rs");
        assert_eq!(replaced, "fix @src/main.rs please");
        assert_eq!(caret, "fix @src/main.rs ".len());

        let cmds = vec![
            SlashCommandEntry {
                name: "compact".into(),
                description: "Compact".into(),
                hint: None,
                source_label: None,
                is_action: true,
                is_sage_builtin: false,
                native_control: None,
            },
            SlashCommandEntry {
                name: "plan".into(),
                description: "Plan".into(),
                hint: None,
                source_label: None,
                is_action: true,
                is_sage_builtin: true,
                native_control: None,
            },
        ];
        assert_eq!(slash_scroll_child_index("/", &cmds, 0), 1);
        assert_eq!(slash_scroll_child_index("/", &cmds, 1), 3);
        assert_eq!(slash_scroll_child_index("/p", &cmds, 0), 1);
    }
}
