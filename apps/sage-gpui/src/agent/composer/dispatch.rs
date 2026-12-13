//! Composer availability gating, prompt composition, context usage, slash dispatch,
//! and active popover router.

use std::collections::HashSet;

use gpui::{AnyElement, App, Entity, Hsla, IntoElement, ParentElement, Styled};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport, ModelOption};
use sage_domain::project::{ProjectListItem, WorkspaceEntry};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_ui_model::{
    ComposerAvailabilityInput, ComposerHarnessDiscoveryPhase, ComposerViewModel,
    project_composer_view,
};
use sage_workbench_store::{ChatPullRequest, DevicePreferences};

use super::context_popover::{ContextUsage, render_context_popover};
use super::inline_popovers::{
    SlashAction, parse_sage_builtin_slash, render_mention_popover, render_slash_popover,
};
use super::location_menus::render_device_popover;
use super::model_menu::{ModelMenuProps, render_model_popover};
use super::popovers::{
    AccessPopoverProps, PlusMenuProps, render_access_popover, render_plus_popover,
};
use super::project_menu::{ProjectPopoverProps, render_branch_popover, render_project_popover};
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::agent::{ChatSlot, resolve_slot_chat_id};
use crate::runtime::SlashCommandEntry;
use crate::state::{
    ActiveOverlay, ComposerAttachment, ComposerContextChip, DRAFT_CHAT_KEY, LoadedChat,
    RightPaneLens, WorkbenchState,
};
use crate::theme::SagePalette;

pub(super) struct ActivePopoverCtx<'a> {
    pub kind: ComposerPopover,
    pub draft: &'a str,
    pub slot_tag: &'a str,
    pub narrow: bool,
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
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub model_flyout: ModelFlyout,
    pub slash_commands: &'a [SlashCommandEntry],
    pub mention_files: &'a [WorkspaceEntry],
    pub mention_loading: bool,
    pub inline_selected_idx: usize,
    pub usage: &'a ContextUsage,
    pub device_prefs: &'a DevicePreferences,
    pub projects: &'a [ProjectListItem],
    pub active_project_id: Option<&'a str>,
    pub is_projectless: bool,
    pub project_filter: &'a str,
    pub repositories: &'a ProjectRepositoryStatus,
    pub chat_prs: &'a [ChatPullRequest],
}

pub(super) fn render_active_popover(
    ctx: &ActivePopoverCtx<'_>,
    project_filter_input: &Entity<InputState>,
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
        ComposerPopover::Slash => render_slash_popover(
            ctx.draft,
            ctx.slash_commands,
            ctx.inline_selected_idx,
            ctx.slot_tag,
            palette,
            composer,
        ),
        ComposerPopover::Mention => render_mention_popover(
            extract_mention_query(ctx.draft).unwrap_or(""),
            ctx.mention_files,
            ctx.mention_loading,
            ctx.inline_selected_idx,
            ctx.slot_tag,
            palette,
            composer,
        ),
        ComposerPopover::Model => render_model_popover(
            &ModelMenuProps {
                harnesses: ctx.harnesses,
                selected_harness_id: ctx.selected_harness_id,
                models: ctx.models,
                models_loading: ctx.models_loading,
                selected_model_id: ctx.selected_model_id,
                selected_effort: ctx.selected_effort,
                starred_models: ctx.starred_models,
                flyout: ctx.model_flyout,
                narrow: ctx.narrow,
                slot_tag: ctx.slot_tag,
            },
            palette,
            state,
            composer,
        ),
        ComposerPopover::Context => render_context_popover(ctx.usage, palette),
        ComposerPopover::Device => {
            render_device_popover(ctx.device_prefs, ctx.slot_tag, palette, state, composer)
        }
        ComposerPopover::Project => render_project_popover(
            &ProjectPopoverProps {
                projects: ctx.projects,
                active_project_id: ctx.active_project_id,
                is_projectless: ctx.is_projectless,
                filter_query: ctx.project_filter,
                slot_tag: ctx.slot_tag,
            },
            project_filter_input,
            palette,
            state,
            composer,
        ),
        ComposerPopover::Branch => render_branch_popover(
            ctx.repositories,
            ctx.chat_prs,
            ctx.slot_tag,
            palette,
            state,
            composer,
        ),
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

pub fn resolve_composer_slash_commands(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
) -> Vec<SlashCommandEntry> {
    let harness_id = s
        .selected_harness()
        .map(|h| h.id.as_str())
        .or(s.selected_harness_id.as_deref())
        .unwrap_or("");
    let (pid, cid, sid, epoch) = match loaded {
        Some(l) => {
            let sid = l.page.current_session_id.as_ref();
            let epoch = sid.and_then(|cur| {
                l.page
                    .sessions
                    .as_slice()
                    .iter()
                    .find(|se| &se.id == cur)
                    .and_then(|se| se.runtime_epoch)
                    .or_else(|| sage_acp_protocol::contract::RuntimeEpoch::new(1).ok())
            });
            (
                Some(l.view.project_id.as_str()),
                Some(l.view.chat_id.as_str()),
                sid.map(|s| s.as_str()),
                epoch,
            )
        }
        None => (None, None, None, None),
    };
    s.runtime
        .slash_commands_for_composer(pid, cid, sid, epoch, harness_id)
}

pub(super) fn format_model_parts(
    models: &[ModelOption],
    sel_model: Option<&str>,
    sel_effort: Option<&str>,
) -> (String, Option<String>) {
    let launched = ModelOption::launched(models, sel_model);
    let base = launched
        .map(|m| m.name.clone())
        .or_else(|| sel_model.map(str::to_owned))
        .unwrap_or_else(|| "Default model".into());
    let has_efforts = launched
        .and_then(|m| m.effort_levels.as_ref())
        .is_some_and(|v| !v.is_empty());
    let eff = if has_efforts {
        sel_effort.filter(|e| !e.is_empty()).map(|effort| {
            let mut ch = effort.chars();
            ch.next()
                .map(|c| format!("{}{}", c.to_uppercase(), ch.as_str()))
                .unwrap_or_default()
        })
    } else {
        None
    };
    (base, eff)
}

pub(super) fn compute_composer_view_model(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
    composed: &str,
    has_images: bool,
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
        has_prompt_content: !composed.trim().is_empty() || has_images,
        ..Default::default()
    })
}

pub(super) fn can_dispatch_composer(
    s: &WorkbenchState,
    loaded: Option<&LoadedChat>,
    composed: &str,
    has_images: bool,
) -> (ComposerViewModel, bool) {
    let vm = compute_composer_view_model(s, loaded, composed, has_images);
    let allowed = vm.can_send || vm.can_queue;
    (vm, allowed)
}

pub(super) fn compose_prompt(
    body: &str,
    attachments: &[ComposerAttachment],
    chips: &[ComposerContextChip],
) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(attachments.len() + chips.len() + 1);
    let slash_first = body.trim_start().starts_with('/');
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
        SlashAction::Usage => {
            s.runtime.spawn_quota_probe();
            s.push_toast("Refreshing provider usage…", false);
            cx.notify();
        }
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
        let attachments = s.attachments_for(&chat_key);
        let images: Vec<_> = attachments
            .iter()
            .filter_map(|a| Some((a.image_media_type?, a.image_bytes.clone()?)))
            .collect();
        let has_images = !images.is_empty();
        let mut composed = compose_prompt(raw, attachments, s.context_chips_for(&chat_key));
        if composed.trim().is_empty() && !has_images {
            return false;
        }
        if composed.trim().is_empty() && has_images {
            composed = "Inspect the attached image.".to_owned();
        }
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let (vm, allowed) = can_dispatch_composer(s, loaded, &composed, has_images);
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
            s.dispatch_prompt_with_images(chat_id, composed, current_plan_mode, images, cx)
                .is_ok()
        };
        if ok {
            s.clear_composer_extras(&chat_key, cx);
        }
        ok
    })
}
