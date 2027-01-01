//! The page of a new chat, before its first message.

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{h_flex, v_flex};

use super::super::ChatSlot;
use super::super::composer::{ComposerView, render_hero_project_popover};
use super::ChatPane;
use super::header::{HeaderRenderProps, render_header};
use super::pane_ops;
use super::pinned_request::render_pinned_request;
use super::selectable_md::{ActiveSelectionScope, SelectionScope};
use super::selection_scope::printable_type_to_focus_text;
use sage_domain::harness::HarnessBrand;
use sage_gpui_core::shell_shared::keybindings::{OpenCommandPalette, SwitchToEditorMode, keys_of};
use sage_gpui_core::state::{
    DRAFT_CHAT_KEY, ReferencedThreadReturn, SubagentTranscriptView, WorkbenchState,
};
use sage_gpui_core::theme::{SagePalette, sage_icon, ui_px};
use sage_gpui_core::ui::words;

pub const STARTER_PROMPTS: [(&str, &str); 3] = [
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
    pub hdr: Option<AnyElement>,
    pub draft: DraftViewProps<'a>,
}

pub(super) struct SnapshotCaptureArgs<'a> {
    pub slot: ChatSlot,
    pub slot_tag: &'static str,
    pub chat_id: Option<&'a str>,
    pub is_split: bool,
    pub narrow: bool,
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
        let state = state_entity.read(cx);
        let palette = state.palette();
        let sub_stack = chat_id.map_or(&[][..], |id| state.subagent_stack_for_chat(id));
        let sub_stack = sub_stack.to_vec();
        let (sub_stack_len, active_sub) = (sub_stack.len(), sub_stack.last().cloned());
        let return_pill = state.return_thread.clone();
        let return_pill = return_pill.filter(|it| chat_id == Some(it.target_chat_id.as_str()));
        let chat_key = chat_id.unwrap_or(DRAFT_CHAT_KEY);
        let loaded = chat_id.and_then(|id| state.chat_pages.get(id));
        let harness_brand = pane_ops::resolve_pane_harness_brand(state, loaded, chat_key);
        let project = state.active_project.as_ref();
        let active_pid = project.map(|project| project.id.clone());
        let project = project.filter(|_| !state.is_active_project_private());
        let harness = state.harness_for_chat(chat_key);
        let draft = DraftViewProps {
            slot_tag: args.slot_tag,
            project_label: project
                .map_or("Choose project", |it| it.name.as_str())
                .to_owned(),
            is_projectless: project.is_none(),
            harness_label: harness
                .map_or("No harness", |it| it.name.as_str())
                .to_owned(),
        };
        let mut hdr_palette = palette;
        hdr_palette.card = gpui::transparent_black();
        let header = render_header(
            state_entity,
            HeaderRenderProps {
                slot: args.slot,
                chat_id,
                subagent_stack: &sub_stack,
                overflow_open: args.overflow_open
                    && sub_stack_len > super::header_breadcrumb::MAX_INLINE_SUBAGENT_CRUMBS,
                narrow: args.narrow,
                on_toggle_overflow: args.on_toggle_overflow,
                is_split: args.is_split,
            },
            &hdr_palette,
            cx,
        );
        let state = state_entity.read(cx);
        let pinned = chat_id.filter(|_| sub_stack_len == 0).and_then(|chat_id| {
            render_pinned_request(state, state_entity, chat_id, args.slot_tag, &palette)
        });
        let shows_header = args.slot != ChatSlot::Editor || sub_stack_len > 0;
        let hdr = shows_header.then(|| {
            v_flex()
                .flex_shrink_0()
                .child(header)
                .children(pinned)
                .into_any_element()
        });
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

pub(super) fn register_chat_selection_listener(slot_tag: &str, cx: &mut gpui::Context<ChatPane>) {
    let scope = SelectionScope::chat(slot_tag);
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

impl ChatPane {
    pub(super) fn keep_transcript_focus(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let focus = &self.selection.transcript_focus;
        if window.focus_lost_restore_target(cx).as_ref() == Some(focus) {
            window.focus(focus, cx);
        }
    }

    pub(super) fn handle_transcript_key_down(
        &mut self,
        ev: &gpui::KeyDownEvent,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        let scope = self.scope();
        if self.scroll_on_key(ev, cx) {
            return;
        }
        let Some(text) = printable_type_to_focus_text(ev) else {
            return;
        };
        if self.selection.active_selection.is_some()
            || self.selection.composer.is_some()
            || !ActiveSelectionScope::selected_text_in_scope(scope, cx)
                .0
                .is_empty()
        {
            return;
        }
        if self.state.read(cx).is_covered() || self.find_is_shown(cx) {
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
    composer: &Entity<ComposerView>,
    palette: &SagePalette,
    cx: &mut App,
) -> AnyElement {
    let hover = palette.row_hover;
    let (slot_tag, projectless) = (props.slot_tag, props.is_projectless);
    let choose_project = {
        let composer = composer.clone();
        move |window: &mut Window, cx: &mut App| {
            composer.update(cx, |composer, cx| {
                composer.toggle_project_popover_from_hero(window, cx);
            });
        }
    };
    let starters = STARTER_PROMPTS.iter().enumerate();
    let starters = starters.map(|(at, (label, prompt))| {
        let (composer, choose_project) = (composer.clone(), choose_project.clone());
        let color = if projectless {
            palette.text_muted
        } else {
            palette.text_secondary
        };
        h_flex()
            .id(SharedString::from(format!("starter-{slot_tag}-{at}")))
            .h(px(30.0))
            .px(px(14.0))
            .rounded_full()
            .bg(palette.composer)
            .border_1()
            .border_color(palette.hairline_strong)
            .cursor_pointer()
            .when(projectless, |starter| starter.opacity(0.55))
            .hover(move |starter| starter.bg(hover))
            .on_click(move |_, window, cx| {
                if projectless {
                    choose_project(window, cx);
                } else {
                    composer.update(cx, |composer, cx| composer.set_draft(prompt, window, cx));
                }
            })
            .text_size(ui_px(12.5))
            .text_color(color)
            .child(*label)
    });
    let starters = h_flex()
        .justify_center()
        .flex_wrap()
        .gap(px(8.0))
        .px(px(24.0))
        .pt(px(12.0))
        .children(starters);

    let hint = |label: &'static str, keys: String| {
        let cap = (!keys.is_empty()).then(|| {
            words(11.0, palette.text_secondary, keys)
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(palette.composer)
                .border_1()
                .border_color(palette.hairline_strong)
        });
        h_flex()
            .flex_shrink_0()
            .gap(px(6.0))
            .child(label)
            .children(cap)
    };
    let is_in_editor = slot_tag == ChatSlot::Editor.tag();

    let hero_project_pop = render_hero_project_popover(composer, palette, cx);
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
                .child(sage_icon(28.0))
                .child(
                    words(24.0, palette.text_primary, "What should we work on?")
                        .pt(px(4.0))
                        .text_center()
                        .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    div()
                        .relative()
                        .child(
                            words(13.0, palette.text_primary, props.project_label.clone())
                                .id(SharedString::from(format!("draft-project-{slot_tag}")))
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .border_b_1()
                                .border_color(palette.hairline_strong)
                                .cursor_pointer()
                                .hover(move |project| project.bg(hover))
                                .font_weight(FontWeight::MEDIUM)
                                .on_click(move |_, window, cx| choose_project(window, cx)),
                        )
                        .children(hero_project_pop),
                )
                .child(words(12.0, palette.text_muted, harness_subtitle))
                .child(starters)
                .children(projectless.then(|| {
                    let text = "Choose a project first to run workspace suggestions.";
                    words(11.0, palette.text_muted, text)
                }))
                .child(
                    h_flex()
                        .pt(px(8.0))
                        .gap(px(6.0))
                        .flex_wrap()
                        .justify_center()
                        .text_size(ui_px(11.5))
                        .text_color(palette.text_muted)
                        .when(!is_in_editor, |hints| {
                            let keys = keys_of(&SwitchToEditorMode, cx);
                            hints.child(hint("Switch to Editor", keys)).child("·")
                        })
                        .child(hint("Command Palette", keys_of(&OpenCommandPalette, cx))),
                ),
        )
        .child(composer.clone())
        .into_any_element()
}
