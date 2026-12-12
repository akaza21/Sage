//! Agent Mode pill composer (`sage-ui-refresh` `C02–C08`, `C15–C18`).

mod attachments;
mod dispatch;
mod inline_popovers;
mod model_menu;
mod pill;
mod popovers;
mod queued;

use gpui::{
    Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Styled,
    Subscription, Task, Window, div, prelude::*, px,
};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::v_flex;
use sage_domain::harness::ModelOption;
use sage_domain::project::WorkspaceEntry;

use self::attachments::prompt_and_load_attachment;
use self::dispatch::{
    ActivePopoverCtx, can_dispatch_composer, compose_prompt, compute_context_usage,
    execute_send_or_queue, execute_slash_action, extract_mention_query, render_active_popover,
};
use self::inline_popovers::{SlashAction, spawn_mention_walk};
use self::pill::{PillProps, render_composer_pill};
use self::queued::{UnderRowProps, render_queued_drawer, render_under_row};
use super::{ChatSlot, brand_color, resolve_slot_chat_id};
use crate::state::{DRAFT_CHAT_KEY, WorkbenchState};
use crate::theme::SagePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ComposerPopover {
    Plus,
    Model,
    Context,
    Access,
    Slash,
    Mention,
}

pub(super) struct ComposerView {
    state: Entity<WorkbenchState>,
    slot: ChatSlot,
    textarea: Entity<TextareaState>,
    active_popover: Option<ComposerPopover>,
    dismissed_popover: Option<ComposerPopover>,
    focused: bool,
    plan_mode: bool,
    next_attach_id: u64,
    mention_files: Vec<WorkspaceEntry>,
    mention_project_id: Option<String>,
    mention_loading: bool,
    mention_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ComposerView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        slot: ChatSlot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let textarea = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 6)
                .submit_on_enter(true)
                .placeholder("Ask anything, @ to mention, / for commands")
        });
        let state_sub = cx.observe(&state, |this, st, cx| {
            let pid = st.read(cx).active_project.as_ref().map(|p| p.id.clone());
            if this.mention_project_id != pid {
                this.mention_files.clear();
                this.mention_project_id = None;
                this.mention_loading = false;
                this.mention_task = None;
            }
            cx.notify();
        });
        let input_sub =
            cx.subscribe_in(
                &textarea,
                window,
                |this, _, ev: &InputEvent, win, cx| match ev {
                    InputEvent::Change => this.sync_inline_popovers(cx),
                    InputEvent::PressEnter { shift, .. } if !shift => this.send_or_queue(win, cx),
                    InputEvent::Focus => {
                        this.focused = true;
                        cx.notify();
                    }
                    InputEvent::Blur => {
                        this.focused = false;
                        cx.notify();
                    }
                    _ => {}
                },
            );
        Self {
            state,
            slot,
            textarea,
            active_popover: None,
            dismissed_popover: None,
            focused: false,
            plan_mode: false,
            next_attach_id: 1,
            mention_files: Vec::new(),
            mention_project_id: None,
            mention_loading: false,
            mention_task: None,
            _subscriptions: vec![state_sub, input_sub],
        }
    }

    pub(super) fn set_draft(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.textarea
            .update(cx, |ta, cx| ta.set_value(text.to_owned(), window, cx));
        self.close_popover(cx);
    }

    pub(super) fn close_popover(&mut self, cx: &mut Context<Self>) {
        self.active_popover = None;
        cx.notify();
    }

    pub(super) fn toggle_popover(&mut self, target: ComposerPopover, cx: &mut Context<Self>) {
        if self.dismissed_popover == Some(target) {
            self.dismissed_popover = None;
            return;
        }
        self.dismissed_popover = None;
        self.active_popover = if self.active_popover == Some(target) {
            None
        } else {
            Some(target)
        };
        cx.notify();
    }

    pub(super) fn toggle_plan_mode(&mut self, cx: &mut Context<Self>) {
        self.plan_mode = !self.plan_mode;
        self.close_popover(cx);
    }

    pub(super) fn pick_attachment(&mut self, cx: &mut Context<Self>) {
        self.active_popover = None;
        let chat_key = resolve_slot_chat_id(self.state.read(cx), self.slot)
            .unwrap_or_else(|| DRAFT_CHAT_KEY.to_owned());
        let attach_id = format!("att-{}", self.next_attach_id);
        self.next_attach_id += 1;
        prompt_and_load_attachment(self.state.clone(), chat_key, attach_id, cx);
        cx.notify();
    }

    fn apply_slash(&mut self, action: SlashAction, win: &mut Window, cx: &mut Context<Self>) {
        execute_slash_action(&self.state, self.slot, &mut self.plan_mode, action, cx);
        self.textarea.update(cx, |ta, cx| ta.set_value("", win, cx));
        self.close_popover(cx);
    }

    pub(super) fn insert_mention(
        &mut self,
        rel_path: &str,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = self.textarea.read(cx).value().to_string();
        let next = match cur.rfind('@') {
            Some(pos) => format!("{}@{rel_path} ", &cur[..pos]),
            None => format!("{cur}@{rel_path} "),
        };
        self.textarea
            .update(cx, |ta, cx| ta.set_value(next, win, cx));
        self.close_popover(cx);
    }

    pub(super) fn send_or_queue(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let raw = self.textarea.read(cx).value().trim().to_owned();
        if execute_send_or_queue(&self.state, self.slot, &raw, self.plan_mode, cx) {
            self.textarea.update(cx, |ta, cx| ta.set_value("", win, cx));
            self.close_popover(cx);
        }
    }

    pub(super) fn cancel_active_turn(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            if let Some(cid) = resolve_slot_chat_id(s, self.slot) {
                s.cancel_turn_for_chat(&cid, cx);
            }
        });
    }

    fn sync_inline_popovers(&mut self, cx: &mut Context<Self>) {
        let text = self.textarea.read(cx).value().to_string();
        if text.starts_with('/') && !text.contains(char::is_whitespace) {
            self.active_popover = Some(ComposerPopover::Slash);
        } else if extract_mention_query(&text).is_some() {
            self.active_popover = Some(ComposerPopover::Mention);
            self.ensure_mention_files(cx);
        } else if matches!(
            self.active_popover,
            Some(ComposerPopover::Slash | ComposerPopover::Mention)
        ) {
            self.active_popover = None;
        }
        cx.notify();
    }

    pub(super) fn finish_mention_walk(
        &mut self,
        req_pid: &str,
        entries: Option<Vec<WorkspaceEntry>>,
        cx: &mut Context<Self>,
    ) {
        if self.mention_project_id.as_deref() == Some(req_pid) {
            if let Some(files) = entries {
                self.mention_files = files;
            }
            self.mention_loading = false;
            self.mention_task = None;
            cx.notify();
        }
    }

    fn ensure_mention_files(&mut self, cx: &mut Context<Self>) {
        if let Some(task) = spawn_mention_walk(
            &self.state,
            &mut self.mention_project_id,
            &mut self.mention_loading,
            &mut self.mention_files,
            cx,
        ) {
            self.mention_task = Some(task);
        }
    }
}

impl Render for ComposerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this_ent = cx.entity();
        let slot_tag = self.slot.tag();
        let draft = self.textarea.read(cx).value().to_string();
        let s = self.state.read(cx);
        let palette = SagePalette::for_ui_theme(s.theme);
        let chat_id = resolve_slot_chat_id(s, self.slot);
        let chat_key = chat_id.as_deref().unwrap_or(DRAFT_CHAT_KEY).to_owned();
        let loaded = chat_id.as_deref().and_then(|id| s.chat_pages.get(id));
        let is_draft = loaded.is_none_or(|l| l.view.turns.is_empty());
        let active_turn = loaded.is_some_and(|l| l.view.cancellable_turn_id.is_some());
        let queued = chat_id
            .as_deref()
            .map(|id| s.queued_prompts_for(id).to_vec())
            .unwrap_or_default();
        let attachments = s.attachments_for(&chat_key).to_vec();
        let chips = s.context_chips_for(&chat_key).to_vec();
        let cur_h = s.selected_harness().cloned();
        let models = cur_h
            .as_ref()
            .map(|h| s.runtime.models_for_harness(&h.id))
            .unwrap_or_default();
        let sel_model = s.selected_model_id.clone();
        let access_mode = s.effective_access_mode(false);
        let access_label = s.effective_access_label();
        let access_modes = cur_h
            .as_ref()
            .map(|h| h.access_modes.as_slice())
            .unwrap_or(&[]);
        let project_name = if s.is_active_project_private() {
            "No project".into()
        } else {
            s.active_project
                .as_ref()
                .map(|p| p.name.clone())
                .unwrap_or_else(|| "No project".into())
        };
        let branch_name = if s.is_active_project_private() {
            None
        } else {
            s.repositories.roots.first().and_then(|r| r.branch.clone())
        };
        let usage = compute_context_usage(loaded, &attachments, &chips);
        let composed = compose_prompt(draft.trim(), &attachments, &chips);
        let (_, send_ok) = can_dispatch_composer(s, loaded, &composed);
        let h_name = cur_h
            .as_ref()
            .map(|h| h.name.clone())
            .unwrap_or_else(|| "Harness".into());
        let h_brand = cur_h.as_ref().and_then(|h| h.brand);
        let h_dot = brand_color(h_brand, &palette);
        let m_label = ModelOption::launched(&models, sel_model.as_deref())
            .map(|m| m.name.clone())
            .or(sel_model.clone())
            .unwrap_or_else(|| "Default model".into());

        let popover_el = self.active_popover.map(|kind| {
            render_active_popover(
                &ActivePopoverCtx {
                    kind,
                    draft: &draft,
                    slot_tag,
                    harness_name: &h_name,
                    harness_brand: h_brand,
                    harness_dot: h_dot,
                    access_mode,
                    access_label: &access_label,
                    access_modes,
                    plan_mode: self.plan_mode,
                    harnesses: &s.harnesses,
                    selected_harness_id: cur_h.as_ref().map(|h| h.id.as_str()),
                    models: &models,
                    selected_model_id: sel_model.as_deref(),
                    mention_files: &self.mention_files,
                    mention_loading: self.mention_loading,
                    usage: &usage,
                },
                &palette,
                &self.state,
                &this_ent,
            )
        });
        let pill = render_composer_pill(
            &PillProps {
                slot_tag,
                chat_key: &chat_key,
                active_popover: self.active_popover,
                focused: self.focused,
                plan_mode: self.plan_mode,
                active_turn,
                has_content: !composed.trim().is_empty(),
                send_ok,
                harness_brand: h_brand,
                harness_dot: h_dot,
                model_label: m_label,
                context_pct: usage.pct(),
                attachments: &attachments,
                chips: &chips,
            },
            &self.textarea,
            &self.state,
            &this_ent,
            &palette,
        );
        let under_row = render_under_row(
            &UnderRowProps {
                slot_tag,
                active_turn,
                is_draft,
                project_name,
                branch_name,
                access_label,
                access_open: self.active_popover == Some(ComposerPopover::Access),
            },
            &this_ent,
            &palette,
        );

        let pop_kind = self.active_popover;
        v_flex()
            .relative()
            .w_full()
            .max_w(px(704.0))
            .mx_auto()
            .px(px(24.0))
            .pt(px(6.0))
            .pb(px(14.0))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dismissed_popover = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dismissed_popover = None),
            )
            .on_action(
                cx.listener(|this, _: &crate::shell::DismissOverlay, _, cx| {
                    if this.active_popover.is_some() {
                        this.close_popover(cx);
                    } else {
                        cx.propagate();
                    }
                }),
            )
            .when(!queued.is_empty(), |d| {
                d.child(render_queued_drawer(
                    &queued,
                    chat_id.as_deref(),
                    slot_tag,
                    &self.state,
                    &palette,
                ))
            })
            .child(pill)
            .child(under_row)
            .when_some(popover_el, |d, pop| {
                let is_right = pop_kind == Some(ComposerPopover::Access);
                let is_full = matches!(
                    pop_kind,
                    Some(ComposerPopover::Plus | ComposerPopover::Slash | ComposerPopover::Mention)
                );
                d.child(
                    div()
                        .id(gpui::SharedString::from(format!(
                            "composer-popover-anchor-{slot_tag}"
                        )))
                        .absolute()
                        .bottom(px(142.0))
                        .when(!is_right, |p| p.left(px(24.0)))
                        .when(is_right || is_full, |p| p.right(px(24.0)))
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                            if let Some(prev) = this.active_popover.take() {
                                if ev.button == MouseButton::Left {
                                    this.dismissed_popover = Some(prev);
                                }
                                cx.notify();
                            }
                        }))
                        .child(pop),
                )
            })
    }
}
