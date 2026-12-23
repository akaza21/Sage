//! Inline clickable Subagent delegation row (`PR-16b` R1), overlapped group mark stack (R2),
//! and unified 9-state lifecycle chip.

#[path = "subagent_ctx.rs"]
mod subagent_ctx;
#[path = "subagent_parts.rs"]
mod subagent_parts;
pub(super) use subagent_ctx::{SubagentRenderCtx, SubagentToolRowInput, render_subagent_tool_item};
pub(super) use subagent_parts::{
    open_as_chat_button, render_mark_stack, render_sagerun_header_bar,
};

use std::borrow::Cow;

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, Role, SharedString, StatefulInteractiveElement as _, Styled as _,
    div, hsla, prelude::FluentBuilder as _, px, transparent_black,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, h_flex};
use sage_ui_model::{SubagentIdentity, SubagentOrigin, SubagentUiState};

use crate::loading::{SpinnerSize, render_spinner};
use crate::state::{SubagentTranscriptRequest, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{Status, status_mark, subagent_status_text};

/// Renders the unified 9-state / stalled status chip shared across R1 rows, R5 Overview,
/// and Sage-run transcript headers.
pub(crate) fn render_subagent_status_chip(
    id: impl Into<SharedString>,
    ui_state: SubagentUiState,
    state_reason: Option<&str>,
    stalled: bool,
    duration_tag: Option<&str>,
    palette: &SagePalette,
) -> AnyElement {
    let amber = hsla(0.11, 0.85, if palette.is_dark { 0.64 } else { 0.42 }, 1.0);
    let amber_bg = hsla(0.11, 0.85, if palette.is_dark { 0.50 } else { 0.46 }, 0.14);
    let (label, fg, bg, dot_color, struck) = if stalled && ui_state.is_active() {
        (
            "No output for 2m".to_owned(),
            amber,
            amber_bg,
            Some(amber),
            false,
        )
    } else {
        match ui_state {
            SubagentUiState::Queued | SubagentUiState::Starting | SubagentUiState::Running => (
                ui_state.label().to_owned(),
                palette.accent_text,
                palette.accent.opacity(0.14),
                Some(palette.accent),
                false,
            ),
            SubagentUiState::WaitingApproval
            | SubagentUiState::WaitingInput
            | SubagentUiState::WaitingSpawnApproval => (
                ui_state.label().to_owned(),
                amber,
                amber_bg,
                Some(amber),
                false,
            ),
            SubagentUiState::Completed => (
                duration_tag
                    .map(str::to_owned)
                    .unwrap_or_else(|| ui_state.label().to_owned()),
                palette.text_dim,
                palette.fill_soft,
                None,
                false,
            ),
            SubagentUiState::Failed => (
                ui_state.label().to_owned(),
                palette.danger,
                palette.danger.opacity(0.14),
                None,
                false,
            ),
            SubagentUiState::Cancelled | SubagentUiState::TimedOut | SubagentUiState::Unknown => (
                ui_state.label().to_owned(),
                palette.text_muted,
                palette.fill_soft,
                None,
                false,
            ),
            SubagentUiState::Orphaned => (
                ui_state.label().to_owned(),
                palette.text_dim,
                palette.fill_soft,
                None,
                true,
            ),
        }
    };
    let chip_id_str: SharedString = id.into();
    let spin_id = SharedString::from(format!("{chip_id_str}-spin"));
    let show_spinner = ui_state == SubagentUiState::Running && !stalled;
    let tip = state_reason
        .filter(|r| !r.trim().is_empty())
        .map(|r| format!("{label}: {r}"));
    h_flex()
        .id(chip_id_str)
        .flex_shrink_0()
        .h(px(18.0))
        .px(px(6.0))
        .gap(px(4.0))
        .items_center()
        .rounded(px(5.0))
        .bg(bg)
        .when_some(tip, |el, t| {
            el.tooltip(move |w, cx| Tooltip::new(t.clone()).build(w, cx))
        })
        .when(show_spinner, |el| {
            el.child(render_spinner(spin_id, SpinnerSize::Xs, fg, true))
        })
        .when(!show_spinner, |el| {
            el.when_some(dot_color, |inner, c| {
                inner.child(div().size(px(5.5)).rounded_full().flex_shrink_0().bg(c))
            })
        })
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .when(struck, |d| d.line_through())
                .child(label),
        )
        .into_any_element()
}

pub(super) struct SubagentRowProps<'a> {
    pub id: String,
    pub parent_chat_id: Option<&'a str>,
    pub item_id: &'a str,
    pub child_thread_id: Option<&'a str>,
    pub role_label: Cow<'a, str>,
    pub summary: &'a str,
    pub identity: SubagentIdentity,
    pub ui_state: SubagentUiState,
    pub state_reason: Option<&'a str>,
    pub stalled: bool,
    pub duration_tag: Option<String>,
    pub is_followup: bool,
    pub workspace_mode: Option<&'a str>,
    pub access_mode: Option<&'a str>,
    pub has_stop_column: bool,
}

const STOP_WIDTH: Pixels = px(34.0);

pub(super) fn is_follow_up(label: &str) -> bool {
    label.starts_with("Sent follow-up to")
}

impl<'a> SubagentRowProps<'a> {
    pub(super) fn with_delegated(self, view: &'a sage_acp_service::SubthreadView) -> Self {
        let role_label = if self.is_followup {
            format!("Sent follow-up to {}", view.title).into()
        } else {
            view.title.as_str().into()
        };
        let wait_reason = view.wait_reason.map(|reason| reason.as_str());
        Self {
            role_label,
            ui_state: SubagentUiState::from_sagerun(view.state.as_str(), wait_reason),
            state_reason: view.state_reason.as_deref(),
            stalled: view.stalled,
            workspace_mode: Some(view.workspace_mode.as_str()),
            access_mode: Some(view.access_mode.as_str()),
            ..self
        }
    }

    fn can_open(&self) -> bool {
        self.parent_chat_id.is_some() && self.child_thread_id.is_some()
    }

    fn needs_spawn_approval(&self) -> bool {
        self.identity.origin == SubagentOrigin::SageRun
            && self.ui_state == SubagentUiState::WaitingSpawnApproval
            && self.can_open()
    }

    pub(super) fn can_stop(&self) -> bool {
        self.identity.origin == SubagentOrigin::SageRun
            && self.ui_state.is_active()
            && !self.needs_spawn_approval()
            && !self.is_followup
            && self.can_open()
    }

    fn status_text(&self) -> &'static str {
        match self.ui_state {
            state if self.stalled && state.is_active() => "No output for 2m",
            state => subagent_status_text(state),
        }
    }

    fn tooltip(&self) -> String {
        let mut tooltip = self.identity.tooltip_for_state(self.ui_state);
        let reason = self.state_reason.filter(|reason| !reason.trim().is_empty());
        for detail in reason.into_iter().chain(self.duration_tag.as_deref()) {
            tooltip.push_str(" · ");
            tooltip.push_str(detail);
        }
        tooltip
    }
}

/// Renders an inline clickable subagent delegation row (`PR-16b` R1) and F1 spawn approval card.
pub(super) fn render_subagent_row(
    props: &SubagentRowProps<'_>,
    known: &SubagentRenderCtx,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let hover = palette.row_hover;
    let clickable = props.can_open();
    let needs_spawn_approval = props.needs_spawn_approval();
    let can_cancel = props.can_stop();
    let st = state.clone();
    let pid = props.parent_chat_id.map(str::to_owned);
    let iid = props.item_id.to_owned();
    let cid = props.child_thread_id.map(str::to_owned);
    let role = props.role_label.clone().into_owned();
    let open_identity = props.identity.clone();
    let open_state = props.ui_state;
    let open_reason = props.state_reason.map(str::to_owned);
    let open_stalled = props.stalled;
    let dbg_id = props.id.clone();
    let tooltip_text = props.tooltip();
    let model_badge = (!props.is_followup && !known.is_narrow)
        .then(|| props.identity.model_display_name.clone())
        .flatten();

    let cancel_st = state.clone();
    let cancel_pid = props.parent_chat_id.map(str::to_owned);
    let cancel_cid = props.child_thread_id.map(str::to_owned);
    let cancel_id = SharedString::from(format!("{}-cancel", props.id));
    let mark_id = SharedString::from(format!("{}-mark", props.id));
    let focus = palette.accent;

    let row = h_flex()
        .id(SharedString::from(props.id.clone()))
        .debug_selector(move || dbg_id.clone())
        .h(px(if props.is_followup { 24.0 } else { 30.0 }))
        .px(px(6.0))
        .gap(px(8.0))
        .items_center()
        .rounded(px(7.0))
        .border_1()
        .border_color(transparent_black())
        .tooltip(move |w, cx| Tooltip::new(tooltip_text.clone()).build(w, cx))
        .when(clickable, |r| {
            r.cursor_pointer()
                .tab_index(0)
                .role(Role::Button)
                .aria_label(props.role_label.clone().into_owned())
                .focus_visible(move |s| s.border_color(focus))
                .hover(move |s| s.bg(hover))
                .on_click(move |_, _, cx| {
                    if let (Some(parent), Some(child)) = (pid.clone(), cid.clone()) {
                        st.update(cx, |s, cx| {
                            s.open_subagent(
                                SubagentTranscriptRequest {
                                    parent_chat_id: parent,
                                    item_id: iid.clone(),
                                    child_thread_id: child,
                                    role_label: role.clone(),
                                    identity: open_identity.clone(),
                                    ui_state: open_state,
                                    state_reason: open_reason.clone(),
                                    stalled: open_stalled,
                                },
                                cx,
                            );
                        });
                    }
                })
        })
        .when(!props.is_followup, |r| {
            let status = Status::of_subagent(props.ui_state);
            r.child(status_mark(mark_id, status, palette))
        })
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(8.0))
                .child(
                    div()
                        .min_w(px(64.0))
                        .truncate()
                        .text_size(px(if props.is_followup { 12.0 } else { 12.5 }))
                        .font_weight(if props.is_followup {
                            FontWeight::NORMAL
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if props.is_followup {
                            palette.text_muted
                        } else {
                            palette.text_primary
                        })
                        .child(props.role_label.clone().into_owned()),
                )
                .when(!props.summary.trim().is_empty(), |name| {
                    name.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(props.summary.to_owned()),
                    )
                }),
        )
        .child(harness_mark(&props.identity.mark, 13.0, palette))
        .when_some(model_badge, |r, model| {
            r.child(
                div()
                    .flex_shrink_0()
                    .max_w(px(160.0))
                    .truncate()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .flex()
                    .items_center()
                    .text_size(px(10.5))
                    .text_color(palette.text_muted)
                    .child(model),
            )
        })
        .when(!props.is_followup && !known.is_narrow, |r| {
            r.child(
                div()
                    .w(px(110.0))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(known.computer.clone()),
            )
        })
        .when(!props.is_followup, |r| {
            r.child(
                div()
                    .min_w(px(72.0))
                    .flex_shrink_0()
                    .text_right()
                    .text_size(px(12.0))
                    .text_color(palette.text_muted)
                    .child(props.status_text()),
            )
        })
        .when(can_cancel, |r| {
            r.child(
                h_flex()
                    .id(cancel_id)
                    .w(STOP_WIDTH)
                    .h(px(19.0))
                    .rounded(px(5.0))
                    .bg(palette.fill_soft)
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.danger)
                    .tooltip(|w, cx| Tooltip::new("Stop sub-agent").build(w, cx))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        if let (Some(parent), Some(child)) =
                            (cancel_pid.clone(), cancel_cid.clone())
                        {
                            cancel_st.update(cx, |s, cx| {
                                s.cancel_delegated_subthread(&parent, &child, cx);
                            });
                        }
                    })
                    .child("Stop"),
            )
        })
        .when(props.has_stop_column && !can_cancel, |r| {
            r.child(div().w(STOP_WIDTH).flex_shrink_0())
        })
        .when(clickable, |r| {
            r.child(
                Icon::new(IconName::ChevronRight)
                    .size(px(11.0))
                    .text_color(palette.text_dim),
            )
        });

    if !needs_spawn_approval {
        return row.into_any_element();
    }
    let is_shared_write = props.workspace_mode == Some("shared")
        && !matches!(props.access_mode, None | Some("readOnly" | "plan"));
    match (props.parent_chat_id, props.child_thread_id) {
        (Some(parent), Some(child)) => subagent_parts::wrap_spawn_approval_card(
            row.into_any_element(),
            &props.id,
            parent,
            child,
            is_shared_write,
            state,
            palette,
        ),
        _ => row.into_any_element(),
    }
}
