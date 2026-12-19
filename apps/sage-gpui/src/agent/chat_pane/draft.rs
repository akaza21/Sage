//! New-chat draft landing view matching Sage's previous layout (centered hero + bottom composer).

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

use super::super::composer::{ComposerView, render_hero_project_popover};
use super::super::{ChatSlot, resolve_slot_chat_id};
use super::ChatPane;
use super::header::{HeaderRenderProps, render_header, slot_owns_chat_controls};
use super::pane_ops;
use super::selectable_md::{ActiveSelectionScope, ChatScopeSlot, SelectionCapture, SelectionScope};
use super::selection_scope::printable_type_to_focus_text;
use crate::state::{ReferencedThreadReturn, SubagentTranscriptView, WorkbenchState};
use crate::theme::{SagePalette, sage_mark_icon};
use sage_domain::harness::HarnessBrand;

const MOD_KEY: &str = if cfg!(target_os = "macos") {
    "Cmd"
} else {
    "Ctrl"
};

const STARTER_PROMPTS: [(&str, &str); 3] = [
    (
        "Explain this codebase",
        "Explain the architecture and entry points of this workspace.",
    ),
    (
        "Review uncommitted changes",
        "Review my current uncommitted Git changes for bugs and edge cases.",
    ),
    (
        "Help debug an issue",
        "Help me debug an issue in this workspace: ask what symptom or failing test I'm seeing, then inspect the relevant code and propose a fix.",
    ),
];

pub(super) struct DraftViewProps<'a> {
    pub slot_tag: &'a str,
    pub project_label: String,
    pub is_projectless: bool,
    pub harness_label: String,
}

pub(super) struct ChatPaneRenderSnapshot<'a> {
    pub palette: SagePalette,
    pub active_sub: Option<SubagentTranscriptView>,
    pub sub_stack_len: usize,
    pub return_pill: Option<ReferencedThreadReturn>,
    pub harness_brand: Option<HarnessBrand>,
    pub active_pid: Option<String>,
    pub hdr: AnyElement,
    pub draft: DraftViewProps<'a>,
}

pub(super) struct SnapshotCaptureArgs<'a> {
    pub slot: ChatSlot,
    pub slot_tag: &'a str,
    pub chat_id: Option<&'a str>,
    pub is_split: bool,
    pub collapse_project_label: bool,
    pub overview: super::pending_turn::OverviewPlacement,
    pub overflow_open: bool,
    pub on_toggle_overflow: super::header_breadcrumb::OverflowToggleHandler,
}

impl<'a> ChatPaneRenderSnapshot<'a> {
    pub(super) fn capture(
        state_entity: &Entity<WorkbenchState>,
        args: SnapshotCaptureArgs<'a>,
        cx: &mut App,
    ) -> Self {
        let chat_id = args.chat_id;
        let (
            palette,
            sub_stack,
            return_pill,
            harness_brand,
            active_pid,
            is_projectless,
            project_label,
            harness_label,
            overview_badge,
        ) = {
            let state = state_entity.read(cx);
            let loaded = chat_id.and_then(|id| state.chat_pages.get(id));
            let sub_stack: Vec<SubagentTranscriptView> = chat_id
                .map(|cid| state.subagent_stack_for_chat(cid).to_vec())
                .unwrap_or_default();
            let return_pill = state
                .return_thread
                .clone()
                .filter(|ret| chat_id == Some(ret.target_chat_id.as_str()));
            let chat_key = chat_id.unwrap_or(crate::state::DRAFT_CHAT_KEY);
            let is_projectless =
                state.is_active_project_private() || state.active_project.is_none();
            let project_label = (!is_projectless)
                .then(|| state.active_project.as_ref().map(|p| p.name.clone()))
                .flatten()
                .unwrap_or_else(|| "Choose project".into());
            let harness_label = state
                .harness_for_chat(chat_key)
                .map_or_else(|| "No harness".into(), |h| h.name.clone());
            (
                state.palette(),
                sub_stack,
                return_pill,
                pane_ops::resolve_pane_harness_brand(state, loaded, chat_key),
                state.active_project.as_ref().map(|p| p.id.clone()),
                is_projectless,
                project_label,
                harness_label,
                match args.overview {
                    super::pending_turn::OverviewPlacement::Collapsed { popover_open } => {
                        Some((crate::shell::overview_unit_count(state), popover_open))
                    }
                    _ => None,
                },
            )
        };
        let sub_stack_len = sub_stack.len();
        let active_sub = sub_stack.last().cloned();
        let mut hdr_palette = palette;
        hdr_palette.card = gpui::transparent_black();
        let hdr = render_header(
            state_entity,
            HeaderRenderProps {
                slot: args.slot,
                chat_id,
                subagent_stack: &sub_stack,
                overflow_open: args.overflow_open
                    && sub_stack_len > super::header_breadcrumb::MAX_INLINE_SUBAGENT_CRUMBS,
                collapse_project_label: args.collapse_project_label,
                on_toggle_overflow: args.on_toggle_overflow,
                is_split: args.is_split,
                overview_badge,
            },
            &hdr_palette,
            cx,
        )
        .into_any_element();
        let draft = DraftViewProps {
            slot_tag: args.slot_tag,
            project_label,
            is_projectless,
            harness_label,
        };
        Self {
            palette,
            active_sub,
            sub_stack_len,
            return_pill,
            harness_brand,
            active_pid,
            hdr,
            draft,
        }
    }
}

pub(super) fn make_overflow_toggle(
    pane: Entity<ChatPane>,
) -> super::header_breadcrumb::OverflowToggleHandler {
    std::rc::Rc::new(move |open: bool, cx: &mut App| {
        pane.update(cx, |this, cx| {
            if this.crumb_overflow_open != open {
                this.crumb_overflow_open = open;
                cx.notify();
            }
        });
    })
}

pub(super) fn compute_chat_pane_width(state: &WorkbenchState, viewport_w: f32) -> (bool, f32) {
    let (sidebar_w, plan) = state.resolve_agent_layout_with_overrides(viewport_w, None, None);
    let right_w = match plan.right_mode {
        crate::state::AgentRightPaneMode::Inline { width } => width,
        _ => 0.0,
    };
    let center_w = (viewport_w - sidebar_w - right_w).max(0.0);
    let pane_w = if plan.show_split {
        center_w * 0.5
    } else {
        center_w
    };
    (plan.show_split, pane_w)
}

pub(super) fn register_chat_selection_listener(slot_tag: &str, cx: &mut gpui::Context<ChatPane>) {
    let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(slot_tag));
    let weak = cx.entity().downgrade();
    ActiveSelectionScope::set_listener(
        scope,
        std::rc::Rc::new(move |capture, _, cx| {
            let _ = weak.update(cx, |pane, cx| {
                pane.selection.active_selection = capture;
                cx.notify();
            });
        }),
        cx,
    );
    cx.on_release(move |_, cx| ActiveSelectionScope::clear_listener(scope, cx))
        .detach();
}

pub(super) fn local_selection_anchor(
    capture: &SelectionCapture,
    bounds: gpui::Bounds<gpui::Pixels>,
) -> (f32, f32, f32, f32) {
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if bw > 20.0 && bh > 20.0 {
        (
            f32::from(capture.anchor_position.x - bounds.origin.x),
            f32::from(capture.anchor_position.y - bounds.origin.y),
            bw,
            bh,
        )
    } else {
        (260.0, 80.0, 640.0, 480.0)
    }
}

impl ChatPane {
    pub(super) fn handle_transcript_key_down(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let scope = SelectionScope::ChatPane(ChatScopeSlot::from_tag(self.slot.tag()));
        if super::scroll_owner::TranscriptScrollOwner::handle_transcript_scroll_key(
            self, ev, scope, cx,
        ) {
            return;
        }
        let Some(text) = printable_type_to_focus_text(ev) else {
            return;
        };
        if self.selection.active_selection.is_some()
            || self.selection.composer.is_some()
            || self.selection.editing_id.is_some()
            || !ActiveSelectionScope::selected_text_in_scope(scope, cx)
                .0
                .is_empty()
        {
            return;
        }
        let blocked = {
            let s = self.state.read(cx);
            let cid = resolve_slot_chat_id(s, self.slot);
            s.overlay.is_some()
                || (s.chat_find_open && slot_owns_chat_controls(s, self.slot, cid.as_deref()))
        };
        if blocked {
            return;
        }
        cx.stop_propagation();
        let inserted = text.to_owned();
        self.composer.update(cx, |comp, cx| {
            comp.focus_and_insert_text(&inserted, window, cx)
        });
    }
}

pub(super) fn render_draft_view(
    props: &DraftViewProps<'_>,
    state: &Entity<WorkbenchState>,
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &mut App,
) -> AnyElement {
    let hover_bg = palette.row_hover;
    let slot_tag = props.slot_tag;
    let mut pills = h_flex()
        .justify_center()
        .flex_wrap()
        .gap(px(8.0))
        .px(px(24.0))
        .pt(px(12.0));

    let projectless = props.is_projectless;
    for (idx, (label, prompt)) in STARTER_PROMPTS.iter().enumerate() {
        let comp = composer.clone();
        let text = (*prompt).to_owned();
        pills = pills.child(
            div()
                .id(SharedString::from(format!("starter-{slot_tag}-{idx}")))
                .h(px(30.0))
                .px(px(14.0))
                .rounded_full()
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
                .flex()
                .items_center()
                .cursor_pointer()
                .when(projectless, |d| d.opacity(0.55))
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, win, cx| {
                    if projectless {
                        comp.update(cx, |c, cx| {
                            c.toggle_project_popover_from_hero(win, cx);
                        });
                    } else {
                        comp.update(cx, |c, cx| c.set_draft(&text, win, cx));
                    }
                })
                .text_size(px(12.5))
                .text_color(if projectless {
                    palette.text_muted
                } else {
                    palette.text_secondary
                })
                .child(*label),
        );
    }

    let kbd = |keys: String| {
        div()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(palette.composer)
            .border_1()
            .border_color(palette.hairline_strong)
            .text_size(px(11.0))
            .text_color(palette.text_secondary)
            .child(keys)
    };

    let picker_comp = composer.clone();
    let hero_project_pop = render_hero_project_popover(slot_tag, state, composer, palette, cx);
    let harness_subtitle = if props.harness_label.eq_ignore_ascii_case("no harness") {
        "No harness selected".to_owned()
    } else {
        format!("with {}", props.harness_label)
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(
            v_flex()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .justify_center()
                .px(px(24.0))
                .gap(px(8.0))
                .child(sage_mark_icon(28.0, palette.text_muted))
                .child(
                    div()
                        .pt(px(4.0))
                        .text_center()
                        .text_size(px(24.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child("What should we work on?"),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id(SharedString::from(format!("draft-project-{slot_tag}")))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .border_b_1()
                                .border_color(palette.hairline_strong)
                                .cursor_pointer()
                                .hover(move |s| s.bg(hover_bg))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.text_primary)
                                .on_click(move |_, win, cx| {
                                    picker_comp.update(cx, |c, cx| {
                                        c.toggle_project_popover_from_hero(win, cx);
                                    });
                                })
                                .child(props.project_label.clone()),
                        )
                        .when_some(hero_project_pop, |d, pop| d.child(pop)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(harness_subtitle),
                )
                .child(pills)
                .when(projectless, |d| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("Choose a project first to run workspace suggestions."),
                    )
                })
                .child(
                    h_flex()
                        .pt(px(8.0))
                        .gap(px(6.0))
                        .items_center()
                        .text_size(px(11.5))
                        .text_color(palette.text_muted)
                        .child("Switch to Editor")
                        .child(kbd(format!("{MOD_KEY}+Shift+E")))
                        .child("·")
                        .child("Command Palette")
                        .child(kbd(format!("{MOD_KEY}+Shift+P"))),
                ),
        )
        .child(composer.clone())
        .into_any_element()
}
