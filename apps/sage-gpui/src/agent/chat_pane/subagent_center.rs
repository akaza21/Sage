use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, px,
};
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_ui_model::SubagentOrigin;

use super::subagent_row::open_as_chat_button;
use crate::state::{SubagentTranscriptView, WorkbenchState};
use crate::theme::{SagePalette, harness_mark};
use crate::ui::{outlined_button, subagent_status_label};

fn subagent_facts(view: &SubagentTranscriptView, state: &WorkbenchState) -> Vec<String> {
    let host_id = state.active_host_id();
    let host_label = if state.is_host_connected(&host_id) {
        state.host_display_name(&host_id)
    } else {
        format!("{} (offline)", state.host_display_name(&host_id))
    };
    let detail = if view.stalled && view.ui_state.is_active() {
        Some("No output for 2m")
    } else {
        view.state_reason.as_deref()
    };
    let mut out = vec![host_label, "Read only".to_owned()];
    if let Some(model) = view.identity.model_display_name.as_deref() {
        out.push(model.to_owned());
    }
    if let Some(d) = detail.filter(|d| !d.trim().is_empty()) {
        out.push(d.to_owned());
    }
    out
}

pub(super) fn subagent_tab_header(
    view: &SubagentTranscriptView,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let facts = subagent_facts(view, state.read(cx));
    let status_id = SharedString::from(format!("subagent-tab-status-{}", view.child_thread_id));
    h_flex()
        .debug_selector(|| "subagent-tab-header".into())
        .flex_shrink_0()
        .h(px(36.0))
        .px(px(12.0))
        .gap(px(12.0))
        .justify_between()
        .border_b_1()
        .border_color(palette.hairline)
        .child(subagent_status_label(status_id, view.ui_state, palette))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(facts.join(" · ")),
        )
        .into_any_element()
}

pub(super) fn subagent_heading(
    view: &SubagentTranscriptView,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
    cx: &App,
) -> AnyElement {
    let s = state.read(cx);
    let project = s.active_project.as_ref();
    let project = project.filter(|_| !s.is_active_project_private());
    let mut facts = Vec::new();
    if let Some(p) = project {
        facts.push(p.name.clone());
    }
    facts.extend(subagent_facts(view, s));
    let status_id = SharedString::from(format!("subagent-status-{}", view.child_thread_id));
    v_flex()
        .debug_selector(|| "subagent-heading".into())
        .items_start()
        .child(subagent_status_label(status_id, view.ui_state, palette))
        .child(
            div()
                .mt(px(14.0))
                .w_full()
                .text_size(px(22.0))
                .font_medium()
                .text_color(palette.text_primary)
                .child(view.role_label.clone()),
        )
        .child(
            h_flex()
                .mt(px(8.0))
                .w_full()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(palette.text_muted)
                .child(harness_mark(&view.identity.mark, 13.0, palette))
                .child(div().min_w_0().truncate().child(facts.join(" · "))),
        )
        .into_any_element()
}

pub(super) fn subagent_actions(
    view: &SubagentTranscriptView,
    state: &Entity<WorkbenchState>,
    palette: &SagePalette,
) -> AnyElement {
    let parent = state.clone();
    h_flex()
        .flex_wrap()
        .gap(px(8.0))
        .child(
            outlined_button("subagent-message-parent", "Message parent", palette)
                .on_click(move |_, _, cx| {
                    parent.update(cx, |state, cx| {
                        state.truncate_subagent_stack(0, cx);
                        state.request_composer_focus();
                    });
                })
                .child(Icon::new(AssetIcon::ArrowUpRight).size(px(13.0))),
        )
        .children(open_as_chat_button(view, state, palette))
        .into_any_element()
}

pub(super) fn read_only_footer(view: &SubagentTranscriptView, palette: &SagePalette) -> AnyElement {
    let is_asking = view.ui_state.is_waiting() && view.identity.origin == SubagentOrigin::SageRun;
    h_flex()
        .flex_shrink_0()
        .h(px(48.0))
        .px(px(16.0))
        .justify_center()
        .border_t_1()
        .border_color(palette.hairline)
        .text_size(px(12.0))
        .text_color(palette.text_muted)
        .child(if is_asking {
            "This subagent needs an answer · Use Open as chat to reply"
        } else {
            "Read-only activity · Send instructions in the parent chat"
        })
        .into_any_element()
}
