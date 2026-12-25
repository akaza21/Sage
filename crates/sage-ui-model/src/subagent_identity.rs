//! Pure subagent identity, harness mark, and 9-state lifecycle model (`CROSS-HARNESS-MCP-SPEC` §3).
//!
//! Built once in Rust and shared by every GPUI subagent surface (inline transcript row,
//! inline group header mark stack, right-pane tab pill, center breadcrumb, and Overview rows)
//! so no surface ever falls back to a robot icon or infers child brand from the composer.

use sage_acp_protocol::lifecycle::{ItemLifecycle, ToolState};
use sage_acp_store::ItemProjection;
use sage_domain::harness::{HarnessBrand, ModelOption};

/// Visual mark for any harness: either a curated official brand asset or a deterministic
/// AA-contrast monogram tile for custom / unbranded bindings (never a robot glyph).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessMark {
    Brand(HarnessBrand),
    Monogram { letter: char, hue_seed: u32 },
}

impl HarnessMark {
    /// Builds a `HarnessMark` from optional curated brand metadata, falling back to a
    /// deterministic monogram derived from the display name or binding id.
    pub fn from_harness(
        brand: Option<HarnessBrand>,
        display_name: &str,
        harness_id: Option<&str>,
    ) -> Self {
        if let Some(brand) = brand {
            return Self::Brand(brand);
        }
        let letter = first_mark_letter(display_name)
            .or_else(|| harness_id.and_then(first_mark_letter))
            .unwrap_or('A');
        let seed_input = non_blank(harness_id).unwrap_or(display_name);
        Self::Monogram {
            letter,
            hue_seed: fnv1a_32(seed_input.as_bytes()),
        }
    }
}

/// Where a subagent's reported harness/model identity came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentitySource {
    /// Live child session head (`SageRun`).
    Session,
    /// Requested binding/model before a session starts (`SageRun`).
    Requested,
    /// Native harness collaboration payload reported a model.
    Reported,
    /// Native harness helper whose payload reported no model (inherits parent harness/model).
    Inherited,
}

impl IdentitySource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Session => "Live child session",
            Self::Requested => "Requested for child",
            Self::Reported => "Reported by harness",
            Self::Inherited => "Model: same as parent (not reported)",
        }
    }
}

/// Whether a subagent is a harness-native helper or a Sage-orchestrated cross-harness child chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentOrigin {
    Native,
    SageRun,
}

/// Unified UI lifecycle chip state for both Sage-run (9 durable states) and native subagents.
/// Unknown native state strings map to `Unknown`, never `Completed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentUiState {
    Queued,
    Starting,
    Running,
    WaitingApproval,
    WaitingInput,
    WaitingSpawnApproval,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    TimedOut,
    Orphaned,
    NotStarted,
    Unknown,
}

impl SubagentUiState {
    pub fn from_sagerun(state: &str, wait_reason: Option<&str>) -> Self {
        match state {
            "queued" | "waiting" if wait_reason == Some("spawnApproval") => {
                Self::WaitingSpawnApproval
            }
            "queued" => Self::Queued,
            "starting" => Self::Starting,
            "running" => Self::Running,
            "waiting" if wait_reason == Some("approval") => Self::WaitingApproval,
            "waiting" => Self::WaitingInput,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            "timedOut" => Self::TimedOut,
            "orphaned" => Self::Orphaned,
            _ => Self::Unknown,
        }
    }

    /// Maps native harness collaboration `agent_states` / tool/item lifecycle onto the unified
    /// chips. Unrecognized non-empty native state strings explicitly become `Unknown`.
    pub fn from_native(
        agent_state: Option<&str>,
        tool_state: Option<ToolState>,
        lifecycle: Option<ItemLifecycle>,
    ) -> Self {
        if let Some(raw) = non_blank(agent_state) {
            return match raw.trim().to_ascii_lowercase().as_str() {
                "queued" | "pending" => Self::Queued,
                "starting" | "initializing" | "pendinginit" => Self::Starting,
                "running" | "in_progress" | "inprogress" | "working" | "active" => Self::Running,
                "waiting_approval" | "waitingapproval" | "approval" => Self::WaitingApproval,
                "waiting" | "waiting_input" | "waitinginput" | "needs_input" => Self::WaitingInput,
                "completed" | "done" | "finished" | "succeeded" | "success" => Self::Completed,
                "failed" | "error" | "errored" => Self::Failed,
                "cancelled" | "canceled" | "shutdown" | "stopped" => Self::Cancelled,
                "interrupted" => Self::Interrupted,
                "timed_out" | "timedout" | "timeout" => Self::TimedOut,
                _ => Self::Unknown,
            };
        }
        match tool_state {
            Some(ToolState::Pending) => Self::Queued,
            Some(ToolState::InProgress) => Self::Running,
            Some(ToolState::WaitingForApproval) => Self::WaitingApproval,
            Some(ToolState::Completed) => Self::Completed,
            Some(ToolState::Failed) => Self::Failed,
            Some(ToolState::Cancelled | ToolState::Declined) => Self::Cancelled,
            None => match lifecycle {
                Some(ItemLifecycle::Completed) => Self::Completed,
                Some(ItemLifecycle::Failed) => Self::Failed,
                Some(ItemLifecycle::Cancelled) => Self::Cancelled,
                Some(_) => Self::Running,
                None => Self::Unknown,
            },
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::NotStarted => "Not started",
            Self::Queued => "Queued",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::WaitingApproval => "Needs approval",
            Self::WaitingInput => "Needs input",
            Self::WaitingSpawnApproval => "Allow start",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
            Self::TimedOut => "Timed out",
            Self::Orphaned => "Orphaned",
            Self::Interrupted => "Interrupted",
            Self::Unknown => "Unknown",
        }
    }

    pub fn of_sage_run_call(child: Option<&str>, call: &ItemProjection) -> Self {
        use ToolState::{Cancelled, Declined, Failed};
        match (
            Self::from_native(None, call.tool_state, Some(call.lifecycle)),
            call.tool_state,
        ) {
            _ if child.is_some() => Self::Unknown,
            (_, Some(Failed | Declined | Cancelled)) => Self::NotStarted,
            (Self::Completed, _) => Self::Unknown,
            (state, _) => state,
        }
    }

    pub const fn is_active(self) -> bool {
        self.is_running_pulse() || self.is_waiting()
    }

    pub const fn is_waiting(self) -> bool {
        matches!(
            self,
            Self::WaitingApproval | Self::WaitingInput | Self::WaitingSpawnApproval
        )
    }

    pub const fn is_running_pulse(self) -> bool {
        matches!(self, Self::Queued | Self::Starting | Self::Running)
    }
}

/// Complete identity record rendered on every subagent surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentIdentity {
    pub harness_id: Option<String>,
    pub mark: HarnessMark,
    pub harness_display_name: String,
    pub model_id: Option<String>,
    pub model_display_name: Option<String>,
    pub effort: Option<String>,
    pub source: IdentitySource,
    pub origin: SubagentOrigin,
}

impl SubagentIdentity {
    fn tooltip_header(&self) -> String {
        let model = non_blank(
            self.model_display_name
                .as_deref()
                .or(self.model_id.as_deref()),
        );
        let mut head = self.harness_display_name.clone();
        if let Some(model) = model {
            head.push_str(" · ");
            head.push_str(model);
        }
        if let Some(effort) = non_blank(self.effort.as_deref()) {
            head.push_str(" · effort ");
            head.push_str(effort);
        }
        head
    }

    /// Canonical R1 / R7 hover tooltip so the user can confirm harness + model at a glance.
    pub fn tooltip(&self) -> String {
        format!("{}\n{}", self.tooltip_header(), self.source.label())
    }

    /// Lifecycle-aware R1 / R7 hover tooltip (`TT1`): never labels completed, failed, cancelled,
    /// timed-out, or orphaned subagents as `"Live child session"`.
    pub fn tooltip_for_state(&self, ui_state: SubagentUiState) -> String {
        use SubagentUiState as State;
        let ended = matches!(
            ui_state,
            State::Completed
                | State::Failed
                | State::Cancelled
                | State::Interrupted
                | State::TimedOut
                | State::Orphaned
        );
        let header = self.tooltip_header();
        match self.source {
            IdentitySource::Session | IdentitySource::Requested if ended => {
                format!("{header}\n{} subagent", ui_state.label())
            }
            IdentitySource::Session if !ui_state.is_active() => format!("{header}\nChild subagent"),
            source => format!("{header}\n{}", source.label()),
        }
    }
}

/// Borrowed catalog slice entry used to resolve brands and model display names purely.
pub struct HarnessCatalogEntry<'a> {
    pub harness_id: &'a str,
    pub binding_id: Option<&'a str>,
    pub brand: Option<HarnessBrand>,
    pub display_name: &'a str,
    pub models: &'a [ModelOption],
}

impl<'a> HarnessCatalogEntry<'a> {
    fn id(&self) -> &'a str {
        self.binding_id.unwrap_or(self.harness_id)
    }
}

/// Input from a Sage-run `SubthreadView` into `resolve_sagerun_identity`.
pub struct SageRunIdentityInput<'a> {
    pub harness_id: Option<&'a str>,
    pub brand: Option<HarnessBrand>,
    pub model_id: Option<&'a str>,
    pub model_display_name: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub identity_source: &'a str,
}

/// Resolves a native harness helper's identity from the **turn's session binding** (never the
/// composer's selected harness) and the collaboration payload's reported model/effort.
pub fn resolve_native_identity(
    turn_session_binding: Option<&str>,
    reported_model_id: Option<&str>,
    reported_effort: Option<&str>,
    catalog: &[HarnessCatalogEntry<'_>],
) -> SubagentIdentity {
    let entry = turn_session_binding.and_then(|binding| find_catalog_entry(catalog, binding));
    let harness_id = entry
        .map(HarnessCatalogEntry::id)
        .or_else(|| non_blank(turn_session_binding));
    let model_id = trimmed(reported_model_id);
    SubagentIdentity {
        model_display_name: model_id
            .as_deref()
            .map(|id| find_catalog_model_name(entry, id).unwrap_or_else(|| id.to_owned())),
        source: if model_id.is_some() {
            IdentitySource::Reported
        } else {
            IdentitySource::Inherited
        },
        model_id,
        effort: trimmed(reported_effort),
        origin: SubagentOrigin::Native,
        ..harness_identity(entry, harness_id, None)
    }
}

/// Resolves a Sage-run cross-harness child's identity from its own persisted `SubthreadView`
/// identity fields and the harness catalog.
pub fn resolve_sagerun_identity(
    input: SageRunIdentityInput<'_>,
    catalog: &[HarnessCatalogEntry<'_>],
) -> SubagentIdentity {
    let entry = input
        .harness_id
        .and_then(|binding| find_catalog_entry(catalog, binding));
    let harness_id = non_blank(input.harness_id).or_else(|| entry.map(HarnessCatalogEntry::id));
    let model_id = trimmed(input.model_id);
    SubagentIdentity {
        model_display_name: model_id
            .as_deref()
            .and_then(|id| find_catalog_model_name(entry, id))
            .or_else(|| trimmed(input.model_display_name))
            .or_else(|| model_id.clone()),
        model_id,
        effort: trimmed(input.effort),
        source: match input.identity_source {
            "session" => IdentitySource::Session,
            "reported" => IdentitySource::Reported,
            "inherited" => IdentitySource::Inherited,
            _ => IdentitySource::Requested,
        },
        ..harness_identity(entry, harness_id, input.brand)
    }
}

fn harness_identity(
    entry: Option<&HarnessCatalogEntry<'_>>,
    harness_id: Option<&str>,
    fallback_brand: Option<HarnessBrand>,
) -> SubagentIdentity {
    let name = entry
        .map(|entry| entry.display_name)
        .or(harness_id)
        .unwrap_or("Agent");
    let brand = entry.and_then(|entry| entry.brand).or(fallback_brand);
    SubagentIdentity {
        harness_id: harness_id.map(str::to_owned),
        mark: HarnessMark::from_harness(brand, name, harness_id),
        harness_display_name: name.to_owned(),
        model_id: None,
        model_display_name: None,
        effort: None,
        source: IdentitySource::Requested,
        origin: SubagentOrigin::SageRun,
    }
}

fn non_blank(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.trim().is_empty())
}

fn trimmed(text: Option<&str>) -> Option<String> {
    non_blank(text).map(|text| text.trim().to_owned())
}

fn find_catalog_entry<'a>(
    catalog: &'a [HarnessCatalogEntry<'a>],
    id: &str,
) -> Option<&'a HarnessCatalogEntry<'a>> {
    catalog
        .iter()
        .find(|e| e.binding_id == Some(id) || e.harness_id == id)
}

fn find_catalog_model_name(
    entry: Option<&HarnessCatalogEntry<'_>>,
    model_id: &str,
) -> Option<String> {
    let model = entry?.models.iter().find(|model| model.id == model_id)?;
    trimmed(Some(&model.name))
}

fn first_mark_letter(raw: &str) -> Option<char> {
    raw.chars()
        .find(|ch| ch.is_alphanumeric())
        .and_then(|ch| ch.to_uppercase().next())
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash: u32, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}
