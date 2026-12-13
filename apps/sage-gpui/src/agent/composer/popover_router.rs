//! Active composer popover router keeping `dispatch.rs` focused on availability and send logic.

use std::collections::HashSet;

use gpui::{AnyElement, Entity, Hsla, IntoElement, ParentElement, ScrollHandle, Styled};
use gpui_component::h_flex;
use gpui_component::input::InputState;
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_domain::harness::{HarnessBrand, HarnessDefinition, ModelOption};
use sage_domain::project::{ProjectListItem, ProjectSummary, WorkspaceEntry};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_git::LocalBranchList;
use sage_workbench_store::{ChatPullRequest, DevicePreferences};

use super::branch_menu::{BranchPopoverProps, render_branch_popover};
use super::context_popover::{ContextUsage, render_context_popover};
use super::dispatch::extract_mention_query;
use super::inline_popovers::{render_mention_popover, render_slash_popover};
use super::location_menus::render_device_popover;
use super::model_menu::{ModelMenuProps, render_model_popover};
use super::popovers::{
    AccessPopoverProps, PlusMenuProps, render_access_popover, render_plus_popover,
};
use super::project_menu::{ProjectPopoverProps, render_project_popover};
use super::{ComposerPopover, ComposerView, ModelFlyout};
use crate::runtime::SlashCommandEntry;
use crate::state::WorkbenchState;
use crate::theme::SagePalette;

pub(super) struct ActivePopoverCtx<'a> {
    pub kind: ComposerPopover,
    pub draft: &'a str,
    pub chat_key: &'a str,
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
    pub disabled_harnesses: &'a [String],
    pub selected_harness_id: Option<&'a str>,
    pub models: &'a [ModelOption],
    pub models_loading: bool,
    pub selected_model_id: Option<&'a str>,
    pub selected_effort: Option<&'a str>,
    pub starred_models: &'a HashSet<String>,
    pub model_flyout: ModelFlyout,
    pub flyout_from_hover: bool,
    pub slash_commands: &'a [SlashCommandEntry],
    pub slash_scroll: &'a ScrollHandle,
    pub mention_files: &'a [WorkspaceEntry],
    pub mention_loading: bool,
    pub inline_selected_idx: usize,
    pub usage: &'a ContextUsage,
    pub device_prefs: &'a DevicePreferences,
    pub projects: &'a [ProjectListItem],
    pub active_project: Option<&'a ProjectSummary>,
    pub active_project_id: Option<&'a str>,
    pub is_projectless: bool,
    pub project_filter: &'a str,
    pub branch_filter: &'a str,
    pub branch_list: Option<&'a LocalBranchList>,
    pub branch_loading: bool,
    pub creating_branch: bool,
    pub repositories: &'a ProjectRepositoryStatus,
    pub chat_prs: &'a [ChatPullRequest],
}

pub(super) fn render_active_popover(
    ctx: &ActivePopoverCtx<'_>,
    project_filter_input: &Entity<InputState>,
    branch_filter_input: &Entity<InputState>,
    new_branch_input: &Entity<InputState>,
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
            ctx.slash_scroll,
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
                disabled_harnesses: ctx.disabled_harnesses,
                selected_harness_id: ctx.selected_harness_id,
                models: ctx.models,
                models_loading: ctx.models_loading,
                selected_model_id: ctx.selected_model_id,
                selected_effort: ctx.selected_effort,
                starred_models: ctx.starred_models,
                flyout: ctx.model_flyout,
                flyout_from_hover: ctx.flyout_from_hover,
                narrow: ctx.narrow,
                chat_key: ctx.chat_key,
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
            &BranchPopoverProps {
                active_project: ctx.active_project,
                repositories: ctx.repositories,
                branch_list: ctx.branch_list,
                branch_loading: ctx.branch_loading,
                branch_filter: ctx.branch_filter,
                creating_branch: ctx.creating_branch,
                prs: ctx.chat_prs,
                slot_tag: ctx.slot_tag,
            },
            branch_filter_input,
            new_branch_input,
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
                    chat_key: ctx.chat_key,
                    slot_tag: ctx.slot_tag,
                },
                palette,
                state,
                composer,
            ))
            .into_any_element(),
    }
}
