//! Composer availability gating, prompt composition, and slash/send dispatch.

use gpui::{App, Entity};
use sage_acp_protocol::contract::RuntimeEpoch;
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
use crate::agent::{ChatSlot, resolve_slot_chat_id, slot_chat_key};
use sage_gpui_core::runtime::SlashCommandEntry;
pub(super) use sage_gpui_core::state::compose_prompt;
use sage_gpui_core::state::{
    ActiveOverlay, LoadedChat, PendingSendSnapshot, UnsentPrompt, WorkbenchState, is_unsent_key,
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
    let live = loaded.and_then(|loaded| {
        let session = loaded.page.current_session()?;
        let binding = session.binding_id.as_str();
        let same_harness =
            selected_binding.is_none_or(|selected| selected == binding) || binding == harness_id;
        same_harness.then_some((&loaded.view, session))
    });
    let epoch = live.and_then(|(_, session)| {
        let first = || RuntimeEpoch::new(1).ok();
        session.runtime_epoch.or_else(first)
    });
    s.runtime.slash_commands_for_composer(
        live.map(|(view, _)| view.project_id.as_str()),
        live.map(|(view, _)| view.chat_id.as_str()),
        live.map(|(_, session)| session.id.as_str()),
        epoch,
        harness_id,
    )
}

pub(super) fn compute_composer_view_model(
    s: &WorkbenchState,
    chat_key: &str,
    loaded: Option<&LoadedChat>,
    (typed, composed): (&str, &str),
    has_images: bool,
) -> ComposerViewModel {
    let active_turn = s.is_chat_busy(chat_key);
    let cur_h = s
        .harness_for_chat(chat_key)
        .or_else(|| s.selected_harness());
    let session = loaded.and_then(|loaded| loaded.page.current_session());
    let discovery_phase =
        if cur_h.is_some_and(|h| h.install_state == "detecting" || h.version_checking) {
            ComposerHarnessDiscoveryPhase::Checking
        } else {
            ComposerHarnessDiscoveryPhase::Ready
        };
    let mut vm = project_composer_view(&ComposerAvailabilityInput {
        active_turn,
        available_binding: cur_h.is_some_and(|h| h.binding_id.is_some()),
        chat_loading: !is_unsent_key(chat_key)
            && loaded.is_none()
            && !active_turn
            && !s.chat_load_errors.contains_key(chat_key),
        harness_available: cur_h.is_some_and(|h| h.install_state == "available"),
        harness_discovery_phase: discovery_phase,
        selected_harness_name: cur_h.map(|h| h.name.clone()),
        use_native_acp: cur_h.is_some_and(|h| h.transport == HarnessTransport::Acp),
        session_state: session.map(|session| session.state),
        session_can_prompt: true,
        effective_prompt_bytes: composed.len(),
        typed_bytes: typed.len(),
        has_prompt_content: !composed.trim().is_empty() || has_images,
        ..Default::default()
    });
    if s.active_host_id().is_remote()
        && s.bootstrap_loaded
        && !s.harnesses.iter().any(|h| {
            h.install_state == "available" || h.install_state == "detecting" || h.version_checking
        })
    {
        let host_name = s.host_display_name(&s.active_host_id());
        let is_connected = s.is_host_connected(&s.active_host_id());
        vm.harness_status = if is_connected {
            "No agents"
        } else {
            "Not connected"
        }
        .to_owned();
        vm.can_send = false;
        vm.can_queue = false;
        vm.can_steer = false;
        vm.is_transient_wait = false;
        vm.disabled_reason = Some(if is_connected {
            format!(
                "No agent is installed on {host_name}. Install Claude Code, Codex, or another supported agent CLI on that host, then refresh harnesses."
            )
        } else {
            s.not_connected_words(&s.active_host_id())
        });
    }
    vm
}

pub(super) fn can_dispatch_composer(
    s: &WorkbenchState,
    chat_key: &str,
    loaded: Option<&LoadedChat>,
    (typed, composed): (&str, &str),
    has_images: bool,
) -> (ComposerViewModel, bool) {
    let vm = compute_composer_view_model(s, chat_key, loaded, (typed, composed), has_images);
    let allowed = vm.can_send || vm.can_queue;
    (vm, allowed)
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
    window_width: Option<f32>,
    cx: &mut App,
) {
    if matches!(slot, ChatSlot::NewThread | ChatSlot::Editor)
        && matches!(action, SlashAction::Overview)
    {
        state.update(cx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Agent, cx)
        });
    }
    state.update(cx, |s, cx| match action {
        SlashAction::ClearDraft => {
            let key = slot_chat_key(s, slot);
            s.clear_composer_extras(&key, cx);
        }
        SlashAction::Changes => s.open_changes_in_editor_from_chat(window_width, cx),
        SlashAction::Overview => s.show_overview(cx),
        SlashAction::Files => {
            s.show_overlay(ActiveOverlay::QuickOpen, cx);
        }
        SlashAction::Usage => s.start_quota_refresh_with_toast(cx),
        SlashAction::Editor => s.set_window_mode(WorkbenchWindowMode::Editor, cx),
        SlashAction::Settings => s.open_settings(cx),
        SlashAction::New => s.create_new_chat(cx),
        SlashAction::Plan => {
            *plan_mode = !*plan_mode;
            let key = slot_chat_key(s, slot);
            s.set_plan_mode(&key, *plan_mode);
            let now = if *plan_mode { "enabled" } else { "disabled" };
            s.push_toast(format!("Plan mode {now}"), false);
            cx.notify();
        }
    });
}

pub(super) fn execute_send_or_queue(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    raw: &str,
    plan_mode: &mut bool,
    open_in_agent: bool,
    window_width: Option<f32>,
    cx: &mut App,
) -> bool {
    // Route exact Sage-local slash commands directly; dispatch all other `/...` commands to the live harness.
    if let Some(action) = parse_sage_builtin_slash(raw) {
        execute_slash_action(state, slot, plan_mode, action, window_width, cx);
        return true;
    }
    let current_plan_mode = *plan_mode;
    state.update(cx, |s, cx| {
        let chat_id = resolve_slot_chat_id(s, slot);
        let chat_key = slot_chat_key(s, slot);
        let attachments = s.attachments_for(&chat_key).to_vec();
        let chips = s.context_chips_for(&chat_key).to_vec();
        let mut images: Vec<_> = attachments
            .iter()
            .filter_map(|a| {
                let bytes = a.image_bytes.as_ref()?;
                s.runtime.remember_attached_image_name(bytes, &a.label);
                Some((a.image_media_type?, bytes.clone()))
            })
            .collect();
        for chip in &chips {
            images.extend(chip.images.iter().cloned());
        }
        let has_images = !images.is_empty();
        let mut composed = compose_prompt(raw, &attachments, &chips);
        if composed.trim().is_empty() && !has_images {
            return false;
        }
        if composed.trim().is_empty() {
            composed = "Inspect the attached image.".to_owned();
        }
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let (vm, allowed) =
            can_dispatch_composer(s, &chat_key, loaded, (raw, &composed), has_images);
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
            if slot == ChatSlot::NewThread {
                let unsent = UnsentPrompt {
                    prompt: composed,
                    plan_mode: current_plan_mode,
                    images,
                    snapshot,
                };
                s.start_thread(unsent, open_in_agent, cx)
            } else {
                s.dispatch_prompt_with_snapshot(
                    chat_id,
                    composed,
                    current_plan_mode,
                    images,
                    Some(snapshot),
                    cx,
                )
            }
            .is_ok()
        };
        if ok {
            s.clear_composer_extras(&chat_key, cx);
        }
        ok
    })
}
