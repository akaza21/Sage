//! Composer availability gating, prompt composition, context usage, and active popover router.

use std::collections::HashSet;

use gpui::{AnyElement, App, Entity, Hsla, IntoElement, ParentElement, Styled};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_acp_core::AvailableCommand;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport, ModelOption};
use sage_domain::project::WorkspaceEntry;
use sage_ui_model::{
    ComposerAvailabilityInput, ComposerHarnessDiscoveryPhase, ComposerViewModel,
    project_composer_view,
};

use super::context_popover::{ContextUsage, render_context_popover};
use super::inline_popovers::{SlashAction, render_mention_popover, render_slash_popover};
use super::model_menu::{ModelMenuProps, render_model_popover};
use super::popovers::{
    AccessPopoverProps, PlusMenuProps, render_access_popover, render_plus_popover,
};
use super::{ComposerPopover, ComposerView};
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use crate::state::{
    ActiveOverlay, ComposerAttachment, ComposerContextChip, DRAFT_CHAT_KEY, LoadedChat,
    RightPaneLens, WorkbenchState,
};
use crate::theme::SagePalette;

pub(super) struct ActivePopoverCtx<'a> {
    pub kind: ComposerPopover,
    pub draft: &'a str,
    pub slot_tag: &'a str,
    pub harness_name: &'a str,
    pub harness_brand: Option<HarnessBrand>,
    pub harness_dot: Hsla,
    pub access_mode: SessionAccessMode,
    pub access_label: &'a str,
    pub access_modes: &'a [AccessModeCapability],
    pub confirm_full_access: bool,
    pub plan_mode: bool,
    pub harnesses: &'a [HarnessDefinition],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub model_filter: &'a str,
    pub starred_only: bool,
    pub acp_commands: &'a [AvailableCommand],
    pub mention_files: &'a [WorkspaceEntry],
    pub mention_loading: bool,
    pub usage: &'a ContextUsage,
}

pub(super) fn render_active_popover(
    ctx: &ActivePopoverCtx<'_>,
    model_filter_input: &Entity<InputState>,
    palette: &SagePalette,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
) -> AnyElement {
    match ctx.kind {
        ComposerPopover::Plus => render_plus_popover(
            &PlusMenuProps {
                harness_name: ctx.harness_name,
                harness_brand: ctx.harness_brand,
                harness_dot: ctx.harness_dot,
                access_label: ctx.access_label,
                plan_mode: ctx.plan_mode,
                slot_tag: ctx.slot_tag,
            },
            palette,
            state,
            composer,
        ),
        ComposerPopover::Slash => {
            render_slash_popover(ctx.draft, ctx.acp_commands, ctx.slot_tag, palette, composer)
        }
        ComposerPopover::Mention => render_mention_popover(
            extract_mention_query(ctx.draft).unwrap_or(""),
            ctx.mention_files,
            ctx.mention_loading,
            ctx.slot_tag,
            palette,
            composer,
        ),
        ComposerPopover::Model => render_model_popover(
            &ModelMenuProps {
                harnesses: ctx.harnesses,
                selected_harness_id: ctx.selected_harness_id,
                models: ctx.models,
                selected_model_id: ctx.selected_model_id,
                selected_effort: ctx.selected_effort,
                starred_models: ctx.starred_models,
                filter_query: ctx.model_filter,
                starred_only: ctx.starred_only,
                slot_tag: ctx.slot_tag,
            },
            model_filter_input,
            palette,
            state,
            composer,
        ),
        ComposerPopover::Context => render_context_popover(ctx.usage, palette),
        ComposerPopover::Access => h_flex()
            .w_full()
            .justify_end()
            .child(render_access_popover(
                &AccessPopoverProps {
                    harness_name: ctx.harness_name,
                    current_mode: ctx.access_mode,
                    admitted: ctx.access_modes,
                    confirm_full_access: ctx.confirm_full_access,
                    slot_tag: ctx.slot_tag,
                },
                palette,
                state,
                composer,
            ))
            .into_any_element(),
    }
}

pub(super) fn resolve_active_slash_commands(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
) -> Vec<AvailableCommand> {
    loaded
        .and_then(|l| {
            let sid = l.page.current_session_id.as_ref()?;
            let epoch = l
                .page
                .sessions
                .as_slice()
                .iter()
                .find(|se| &se.id == sid)
                .and_then(|se| se.runtime_epoch)
                .or_else(|| sage_acp_protocol::contract::RuntimeEpoch::new(1).ok())?;
            Some(s.runtime.available_slash_commands(
                l.view.project_id.as_str(),
                l.view.chat_id.as_str(),
                sid.as_str(),
                epoch,
            ))
        })
        .unwrap_or_default()
}

pub(super) fn format_model_label(
    models: &[ModelOption],
    sel_model: Option<&str>,
    sel_effort: Option<&str>,
) -> String {
    let base = ModelOption::launched(models, sel_model)
        .map(|m| m.name.clone())
        .or_else(|| sel_model.map(str::to_owned))
        .unwrap_or_else(|| "Default model".into());
    match sel_effort {
        Some(effort) if !effort.is_empty() => {
            let mut ch = effort.chars();
            let cap = ch
                .next()
                .map(|c| format!("{}{}", c.to_uppercase(), ch.as_str()))
                .unwrap_or_default();
            format!("{base} · {cap}")
        }
        _ => base,
    }
}

pub(super) fn compute_composer_view_model(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
    composed: &str,
) -> ComposerViewModel {
    let active_turn = loaded.is_some_and(|l| l.view.cancellable_turn_id.is_some());
    let cur_h = s.selected_harness();
    let session_state = loaded.and_then(|l| {
        let sid = l.page.current_session_id.as_ref()?;
        l.page
            .sessions
            .as_slice()
            .iter()
            .find(|se| se.id == *sid)
            .map(|se| se.state)
    });
    let discovery_phase = if cur_h.is_some_and(|h| h.install_state == "detecting") {
        ComposerHarnessDiscoveryPhase::Checking
    } else {
        ComposerHarnessDiscoveryPhase::Ready
    };
    project_composer_view(&ComposerAvailabilityInput {
        active_turn,
        available_binding: cur_h.is_some_and(|h| h.binding_id.is_some()),
        harness_available: cur_h.is_some_and(|h| h.install_state == "available"),
        harness_discovery_phase: discovery_phase,
        selected_harness_name: cur_h.map(|h| h.name.clone()),
        use_native_acp: cur_h.is_some_and(|h| h.transport == HarnessTransport::Acp),
        session_state,
        session_can_prompt: true,
        effective_prompt_bytes: composed.len(),
        has_prompt_content: !composed.trim().is_empty(),
        ..Default::default()
    })
}

pub(super) fn can_dispatch_composer(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
    composed: &str,
) -> (ComposerViewModel, bool) {
    let vm = compute_composer_view_model(s, loaded, composed);
    let allowed = vm.can_send || vm.can_queue;
    (vm, allowed)
}

pub(super) fn compose_prompt(
    body: &str,
    attachments: &[ComposerAttachment],
    chips: &[ComposerContextChip],
) -> String {
    let mut parts: Vec<String> = attachments
        .iter()
        .map(|a| format!("[Attachment: {} ({})]\n{}", a.label, a.kind, a.content))
        .collect();
    parts.extend(
        chips
            .iter()
            .map(|c| format!("[Context: {}]\n{}", c.label, c.payload)),
    );
    if !body.is_empty() {
        parts.push(body.to_owned());
    }
    parts.join("\n\n")
}

pub(super) fn compute_context_usage(
    loaded: Option<&LoadedChat>,
    attachments: &[ComposerAttachment],
    chips: &[ComposerContextChip],
) -> ContextUsage {
    let usage = loaded.and_then(|c| {
        c.page
            .turns
            .as_slice()
            .iter()
            .rev()
            .find_map(|t| t.usage.as_ref())
    });
    let bytes: usize = attachments.iter().map(|a| a.content.len()).sum::<usize>()
        + chips.iter().map(|c| c.payload.len()).sum::<usize>();
    ContextUsage {
        input_tokens: usage.map(|u| u.input_tokens).unwrap_or(0),
        output_tokens: usage.map(|u| u.output_tokens).unwrap_or(0),
        attached_tokens: (bytes / 4) as u64,
        window_tokens: usage.and_then(|u| u.context_window).map(u64::from),
    }
}

pub(super) fn extract_mention_query(text: &str) -> Option<&str> {
    (!text.ends_with(char::is_whitespace))
        .then(|| text.split_whitespace().last()?.strip_prefix('@'))
        .flatten()
}

pub(super) fn execute_slash_action(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    plan_mode: &mut bool,
    action: SlashAction,
    cx: &mut App,
) {
    match action {
        SlashAction::Clear => {
            state.update(cx, |s, cx| {
                let key =
                    resolve_slot_chat_id(s, slot).unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
                s.clear_composer_extras(&key, cx);
            });
        }
        SlashAction::Plan => *plan_mode = !*plan_mode,
        SlashAction::Review => state.update(cx, |s, cx| {
            s.right_pane_lens = RightPaneLens::Changes;
            s.set_right_pane(true, s.right_pane_expanded, cx);
            cx.notify();
        }),
        SlashAction::Files => state.update(cx, |s, cx| {
            s.overlay = Some(ActiveOverlay::QuickOpen);
            cx.notify();
        }),
        SlashAction::New => state.update(cx, |s, cx| {
            s.create_chat_in_active_project(cx);
        }),
    }
}

pub(super) fn execute_send_or_queue(
    state: &Entity<WorkbenchState>,
    slot: ChatSlot,
    raw: &str,
    plan_mode: bool,
    cx: &mut App,
) -> bool {
    state.update(cx, |s, cx| {
        let chat_id = resolve_slot_chat_id(s, slot);
        let chat_key = chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY).to_owned();
        let composed = compose_prompt(
            raw,
            s.attachments_for(&chat_key),
            s.context_chips_for(&chat_key),
        );
        if composed.trim().is_empty() {
            return false;
        }
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let (vm, allowed) = can_dispatch_composer(s, loaded, &composed);
        if !allowed {
            if let Some(reason) = vm.disabled_reason {
                s.push_toast(reason, true);
                cx.notify();
            }
            return false;
        }
        let ok = if vm.can_queue {
            chat_id
                .as_deref()
                .is_some_and(|cid| s.queue_prompt(cid, composed, cx))
        } else {
            s.dispatch_prompt_to_chat(chat_id, composed, plan_mode, cx)
                .is_ok()
        };
        if ok {
            s.clear_composer_extras(&chat_key, cx);
        }
        ok
    })
}
